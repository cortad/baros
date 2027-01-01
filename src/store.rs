use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::fs::{Pending, write_atomic_in};
use crate::id::Id;

/// Immutable objects named by the BLAKE3 hash of their bytes, one file each, fanned out by the
/// first byte of the hash. An object never changes once written, so writers need no lock: two
/// processes storing the same bytes race to rename identical files into the same place.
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

    /// Whether the object is here. An empty file only counts for the empty object: a crash
    /// before delayed allocation reached the disk leaves a renamed object with no bytes, and
    /// treating it as absent lets the next fetch or add write it again.
    pub fn contains(&self, id: &Id) -> bool {
        fs::metadata(self.path(id)).is_ok_and(|m| m.len() > 0 || *id == Id::of(b""))
    }

    /// Reads an object and checks that its bytes still hash to its name.
    pub fn read(&self, id: &Id) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.read_into(id, &mut bytes)?;
        Ok(bytes)
    }

    /// Like [`Store::read`], into a buffer the caller reuses across objects.
    pub fn read_into(&self, id: &Id, buf: &mut Vec<u8>) -> Result<()> {
        buf.clear();
        match File::open(self.path(id)).and_then(|mut f| f.read_to_end(buf)) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                bail!("object {id} is missing; `baros fetch` brings in what a remote has")
            }
            Err(e) => return Err(e).with_context(|| format!("cannot read object {id}")),
        }
        if Id::of(buf) != *id {
            bail!("object {id} is corrupt: its bytes no longer match its hash");
        }
        Ok(())
    }

    pub fn write(&self, bytes: &[u8]) -> Result<Id> {
        let id = Id::of(bytes);
        self.insert(&id, bytes)?;
        Ok(id)
    }

    /// Stores bytes whose hash the caller has already computed or verified. A file of the wrong
    /// length, which a crash before its bytes reached the disk can leave, is written again.
    pub fn insert(&self, id: &Id, bytes: &[u8]) -> Result<()> {
        let path = self.path(id);
        if !fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) {
            write_atomic_in(&path, bytes, false)
                .with_context(|| format!("cannot write object {id}"))?;
        }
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
mod tests {
    use super::*;

    #[test]
    fn writes_are_idempotent_and_verified_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("objects"));
        let id = store.write(b"checkpoint").unwrap();
        assert_eq!(store.write(b"checkpoint").unwrap(), id);
        assert_eq!(store.read(&id).unwrap(), b"checkpoint");

        fs::write(store.path(&id), b"tampered!!").unwrap();
        assert!(store.read(&id).unwrap_err().to_string().contains("corrupt"));

        fs::write(store.path(&id), b"torn").unwrap();
        store.insert(&id, b"checkpoint").unwrap();
        assert_eq!(store.read(&id).unwrap(), b"checkpoint");
        store.persist().unwrap();
    }
}
