use std::fs::{self, File};
use std::io::{self, Read};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use super::Remote;
use crate::fs::{Pending, files_below, write_atomic_in};
use crate::lock::Lock;
use crate::object::MAX_OBJECT;

/// A remote in a directory. Refs move under an advisory lock on `lock`, which holds on local
/// disks and NFSv4; on volumes without working locks, use a bucket.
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
        let file = match File::open(self.root.join(key)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(e)
                    .with_context(|| format!("cannot read {key} from {}", self.root.display()));
            }
        };
        let mut bytes = Vec::new();
        file.take(MAX_OBJECT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_OBJECT {
            bail!(
                "{key} in {} is larger than any object baros writes",
                self.root.display()
            );
        }
        Ok(Some(bytes))
    }

    fn put(&self, key: &str, bytes: &[u8]) -> Result<bool> {
        let path = self.root.join(key);
        let existing = fs::metadata(&path).ok().map(|m| m.len());
        if existing != Some(bytes.len() as u64) {
            write_atomic_in(&path, bytes, false)
                .with_context(|| format!("cannot write {key} to {}", self.root.display()))?;
        }
        self.pending.push(path);
        Ok(existing.is_none())
    }

    fn delete(&self, key: &str) -> Result<()> {
        match fs::remove_file(self.root.join(key)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("cannot delete {key} from {}", self.root.display()))
            }
            _ => Ok(()),
        }
    }

    fn exists(&self, key: &str) -> Result<bool> {
        Ok(fs::metadata(self.root.join(key)).is_ok_and(|m| m.is_file()))
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>> {
        Ok(files_below(&self.root, prefix)?)
    }

    fn list_sized(&self, prefix: &str) -> Result<Vec<(String, u64)>> {
        let mut out = Vec::new();
        for key in self.list(prefix)? {
            match fs::metadata(self.root.join(&key)) {
                Ok(meta) => out.push((key, meta.len())),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("cannot read {key}")),
            }
        }
        Ok(out)
    }

    fn swap(&self, key: &str, old: Option<&[u8]>, new: &[u8]) -> Result<bool> {
        self.pending
            .flush()
            .context("cannot flush objects to the remote's disk")?;
        let _lock = Lock::acquire(&self.root.join("lock"))?;
        if self.get(key)?.as_deref() != old {
            return Ok(false);
        }
        write_atomic_in(&self.root.join(key), new, true)
            .with_context(|| format!("cannot update {key}"))?;
        Ok(true)
    }
}
