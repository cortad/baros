use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use crate::delta::{self, Base, Frame};
use crate::fs::{Pending, write_atomic_in};
use crate::id::Id;
use crate::object::{Kind, List, MAX_OBJECT};

mod previous;

pub use previous::Previous;

/// How many deltas reading one chunk may decode, counting those its base needs in turn. A chunk
/// whose delta would take more is stored whole, so every version reads within this bound.
pub const MAX_DECODES: u32 = 16;

const DELTA_SUFFIX: &str = ".delta";

/// Immutable objects named by the BLAKE3 hash of their bytes, one file each, fanned out by the
/// first byte of the hash. An object never changes once written, so writers need no lock: two
/// processes storing the same bytes race to rename identical files into the same place.
///
/// A chunk can instead be kept as a delta against the previous version of its file, in a file
/// beside where the whole object would go. Reading decodes it and checks the result against its
/// id like any object. Whole objects win when both forms exist.
pub struct Store {
    objects: PathBuf,
    pending: Pending,
}

impl Store {
    pub fn new(objects: PathBuf) -> Store {
        Store {
            objects,
            pending: Pending::default(),
        }
    }

    pub fn path(&self, id: &Id) -> PathBuf {
        let hex = id.to_string();
        self.objects.join(&hex[..2]).join(&hex[2..])
    }

    fn delta_path(&self, id: &Id) -> PathBuf {
        let mut path = self.path(id).into_os_string();
        path.push(DELTA_SUFFIX);
        path.into()
    }

    /// Whether the object is here. An empty file only counts for the empty object: a crash
    /// before delayed allocation reached the disk leaves a renamed object with no bytes, and
    /// treating it as absent lets the next fetch or add write it again.
    pub fn contains(&self, id: &Id) -> bool {
        self.whole_len(id)
            .is_some_and(|n| n > 0 || *id == Id::of(b""))
            || self.has_delta(id)
    }

    fn whole_len(&self, id: &Id) -> Option<u64> {
        fs::metadata(self.path(id)).ok().map(|m| m.len())
    }

    fn has_delta(&self, id: &Id) -> bool {
        fs::metadata(self.delta_path(id)).is_ok_and(|m| m.len() >= delta::HEADER_LEN as u64)
    }

    /// Reads an object and checks that its bytes still hash to its name.
    pub fn read(&self, id: &Id) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.read_into(id, &mut bytes)?;
        Ok(bytes)
    }

    /// Like [`Store::read`], into a buffer the caller reuses across objects.
    pub fn read_into(&self, id: &Id, buf: &mut Vec<u8>) -> Result<()> {
        let mut budget = MAX_DECODES;
        self.read_within(id, buf, &mut budget)
    }

    /// Reads an object, decoding at most `budget` deltas on the way and taking them off it.
    fn read_within(&self, id: &Id, buf: &mut Vec<u8>, budget: &mut u32) -> Result<()> {
        buf.clear();
        match File::open(self.path(id)).and_then(|mut f| f.read_to_end(buf)) {
            Ok(0) if *id != Id::of(b"") && self.has_delta(id) => self.decode(id, buf, budget)?,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.decode(id, buf, budget)?,
            Err(e) => return Err(e).with_context(|| format!("cannot read object {id}")),
        }
        if Id::of(buf) != *id {
            bail!("object {id} is corrupt: its bytes no longer match its hash");
        }
        Ok(())
    }

    fn decode(&self, id: &Id, buf: &mut Vec<u8>, budget: &mut u32) -> Result<()> {
        let mut frame = Vec::new();
        match File::open(self.delta_path(id))
            .and_then(|f| f.take(MAX_OBJECT).read_to_end(&mut frame))
        {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                bail!("object {id} is missing; `baros fetch` brings in what a remote has")
            }
            Err(e) => return Err(e).with_context(|| format!("cannot read object {id}")),
        }
        let corrupt = || format!("object {id} is corrupt");
        let frame = Frame::parse(&frame).with_context(corrupt)?;
        *budget = budget
            .checked_sub(1)
            .with_context(|| format!("object {id} takes more than {MAX_DECODES} deltas to read"))?;
        let base = self.range(&frame.base, budget).with_context(corrupt)?;
        frame.apply(&base, buf).with_context(corrupt)
    }

    /// The bytes a delta was made against.
    fn range(&self, base: &Base, budget: &mut u32) -> Result<Vec<u8>> {
        let (at, end) = (base.offset, base.offset + base.len as u64);
        let pieces = match base.kind {
            Kind::List => self.placed(&base.id, budget)?,
            _ => vec![(base.id, 0, u64::MAX)],
        };
        let mut out = Vec::with_capacity(base.len);
        let mut chunk = Vec::new();
        for (id, start, _) in pieces
            .into_iter()
            .filter(|&(_, s, n)| s < end && s + n > at)
        {
            self.read_within(&id, &mut chunk, budget)?;
            let from = at.saturating_sub(start) as usize;
            let to = ((end - start) as usize).min(chunk.len());
            ensure!(from < to, "a delta's base lies past the end of its file");
            out.extend_from_slice(&chunk[from..to]);
        }
        ensure!(
            out.len() == base.len,
            "a delta's base is shorter than it says"
        );
        Ok(out)
    }

    /// The chunks of a list with the offset and length of each. The list is read within the
    /// caller's budget, so a list stored as a delta of itself cannot recurse without end.
    fn placed(&self, list: &Id, budget: &mut u32) -> Result<Vec<(Id, u64, u64)>> {
        let mut bytes = Vec::new();
        self.read_within(list, &mut bytes, budget)?;
        let mut at = 0u64;
        let mut out = Vec::new();
        for (id, len) in List::decode(&bytes)?.chunks {
            out.push((id, at, len));
            at = at
                .checked_add(len)
                .context("a list holds more bytes than a file can")?;
        }
        Ok(out)
    }

    pub fn write(&self, bytes: &[u8]) -> Result<Id> {
        let id = Id::of(bytes);
        self.insert(&id, bytes)?;
        Ok(id)
    }

    /// Stores bytes whose hash the caller has already computed or verified. A file of the wrong
    /// length, which a crash before its bytes reached the disk can leave, is written again.
    pub fn insert(&self, id: &Id, bytes: &[u8]) -> Result<()> {
        let whole = self.whole_len(id);
        let path = if whole.is_none() && self.has_delta(id) {
            self.delta_path(id)
        } else {
            let path = self.path(id);
            if whole != Some(bytes.len() as u64) {
                write_atomic_in(&path, bytes, false)
                    .with_context(|| format!("cannot write object {id}"))?;
            }
            path
        };
        self.pending.push(path);
        Ok(())
    }

    /// Stores a chunk that starts at `at` in a new version of a file, as a delta against the
    /// previous version when that is clearly smaller.
    pub fn insert_against(
        &self,
        id: &Id,
        bytes: &[u8],
        at: u64,
        previous: &mut Previous,
    ) -> Result<()> {
        if self.whole_len(id).is_some() || self.has_delta(id) {
            return self.insert(id, bytes);
        }
        let Some(frame) = previous.encode(bytes, at)? else {
            return self.insert(id, bytes);
        };
        let path = self.delta_path(id);
        write_atomic_in(&path, &frame, false)
            .with_context(|| format!("cannot write object {id}"))?;
        self.pending.push(path);
        Ok(())
    }

    /// Waits until every object this process wrote is on the disk. Called before any ref, HEAD
    /// or index that could name them is written, so a power loss never leaves a name without
    /// its object.
    pub fn persist(&self) -> Result<()> {
        self.pending.flush().context("cannot flush objects to disk")
    }

    pub fn root(&self) -> &Path {
        &self.objects
    }
}

#[cfg(test)]
mod tests;
