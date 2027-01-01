//! Storing the chunks of a new version of a file as deltas against the one before.

use anyhow::Result;

use super::{MAX_DECODES, Store};
use crate::delta::{self, Base};
use crate::id::Id;
use crate::object::{FileRef, Kind};

/// How many recently read chunks of the previous version to keep. A new chunk's range covers
/// two or three old ones, and the next new chunk starts inside the last of them.
const RECENT: usize = 4;

/// The previous version of a file, which the chunks of its new version are encoded against.
pub struct Previous<'a> {
    store: &'a Store,
    file: FileRef,
    /// Each chunk of the previous version with its offset and length.
    pieces: Vec<(Id, u64, u64)>,
    /// Chunks read lately, with how many deltas reading each one decoded.
    recent: Vec<(Id, Vec<u8>, u32)>,
}

impl Store {
    /// The previous version of a file, if the store can read its chunk list.
    pub fn previous(&self, file: FileRef) -> Result<Previous<'_>> {
        let pieces = match file.kind {
            Kind::List => self.placed(&file.id, &mut 0)?,
            Kind::Blob => vec![(file.id, 0, file.size)],
            Kind::Tree => anyhow::bail!("a tree has no previous version as a file"),
        };
        Ok(Previous {
            store: self,
            file,
            pieces,
            recent: Vec::new(),
        })
    }
}

impl Previous<'_> {
    /// The delta of `chunk`, which starts at `at` in the new version, if it is clearly smaller
    /// than the chunk and reading it back stays within [`MAX_DECODES`].
    pub fn encode(&mut self, chunk: &[u8], at: u64) -> Result<Option<Vec<u8>>> {
        let len = (chunk.len() as u64).min(self.file.size.saturating_sub(at)) as usize;
        if len == 0 {
            return Ok(None);
        }
        let mut budget = MAX_DECODES - 1;
        let Some(bytes) = self.range(at, len, &mut budget) else {
            return Ok(None);
        };
        let base = Base {
            kind: self.file.kind,
            id: self.file.id,
            offset: at,
            len,
        };
        let frame = delta::encode(chunk, &base, &bytes)?;
        Ok((frame.len() <= chunk.len() / 8 * 7).then_some(frame))
    }

    /// `len` bytes at `at` in the previous version, charging `budget` the decodes that reading
    /// them without this cache would take. `None` when they cannot be read within it.
    fn range(&mut self, at: u64, len: usize, budget: &mut u32) -> Option<Vec<u8>> {
        let end = at + len as u64;
        let mut out = Vec::with_capacity(len);
        let wanted: Vec<(Id, u64, u64)> = self
            .pieces
            .iter()
            .filter(|&&(_, start, n)| start < end && start + n > at)
            .copied()
            .collect();
        for (id, start, n) in wanted {
            let (bytes, cost) = self.chunk(&id)?;
            *budget = budget.checked_sub(cost)?;
            if bytes.len() as u64 != n {
                return None;
            }
            let from = at.saturating_sub(start) as usize;
            let to = (end - start).min(n) as usize;
            out.extend_from_slice(&bytes[from..to]);
        }
        (out.len() == len).then_some(out)
    }

    fn chunk(&mut self, id: &Id) -> Option<(&[u8], u32)> {
        let found = match self.recent.iter().position(|(seen, ..)| seen == id) {
            Some(i) => i,
            None => {
                let mut left = MAX_DECODES;
                let mut bytes = Vec::new();
                self.store.read_within(id, &mut bytes, &mut left).ok()?;
                if self.recent.len() == RECENT {
                    self.recent.remove(0);
                }
                self.recent.push((*id, bytes, MAX_DECODES - left));
                self.recent.len() - 1
            }
        };
        let (_, bytes, cost) = &self.recent[found];
        Some((bytes, *cost))
    }
}
