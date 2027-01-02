use std::io;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use super::Remote;
use super::confined;
use crate::fs::{Pending, files_below};
use crate::lock::Lock;
use crate::object::MAX_OBJECT;

/// A remote in a directory. Refs move under an advisory lock on `lock`, which holds on local
/// disks and NFSv4; on volumes without working locks, use a bucket. Nothing below the root
/// is reached through a link: see [`confined`].
pub struct Dir {
    root: PathBuf,
    pending: Pending,
}

impl Dir {
    pub fn new(path: &str) -> Dir {
        Dir {
            root: PathBuf::from(path),
            pending: Pending::default(),
        }
    }
}

impl Remote for Dir {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let bytes = confined::read(&self.root, key, MAX_OBJECT)
            .with_context(|| format!("cannot read {key} from {}", self.root.display()))?;
        if bytes.as_ref().is_some_and(|b| b.len() as u64 > MAX_OBJECT) {
            bail!(
                "{key} in {} is larger than any object baros writes",
                self.root.display()
            );
        }
        Ok(bytes)
    }

    fn put(&self, key: &str, bytes: &[u8]) -> Result<bool> {
        let existing = confined::file_len(&self.root, key);
        if existing != Some(bytes.len() as u64) {
            confined::write(&self.root, key, bytes, false)
                .with_context(|| format!("cannot write {key} to {}", self.root.display()))?;
        }
        self.pending.push(self.root.join(key));
        Ok(existing.is_none())
    }

    fn delete(&self, key: &str) -> Result<()> {
        match confined::remove(&self.root, key) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("cannot delete {key} from {}", self.root.display()))
            }
            _ => Ok(()),
        }
    }

    fn exists(&self, key: &str) -> Result<bool> {
        Ok(confined::file_len(&self.root, key).is_some())
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>> {
        Ok(files_below(&self.root, prefix)?)
    }

    fn swap(&self, key: &str, old: Option<&[u8]>, new: &[u8]) -> Result<bool> {
        self.pending
            .flush()
            .context("cannot flush objects to the remote's disk")?;
        let _lock = Lock::acquire(&self.root.join("lock"))?;
        if self.get(key)?.as_deref() != old {
            return Ok(false);
        }
        confined::write(&self.root, key, new, true)
            .with_context(|| format!("cannot update {key}"))?;
        Ok(true)
    }
}
