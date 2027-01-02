use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

const PATIENCE: Duration = Duration::from_secs(30);
const MOMENT: Duration = Duration::from_secs(1);

/// An exclusive advisory lock on one file, held for as long as the value lives. The kernel
/// releases it when the process exits, so a crashed writer never leaves a stale lock behind.
pub struct Lock {
    _file: File,
}

impl Lock {
    /// Takes the lock, or gives up once another process has held it for thirty seconds.
    pub fn acquire(path: &Path) -> Result<Lock> {
        let file = open(path)?;
        if !try_within(&file, path, PATIENCE)? {
            bail!(
                "another baros process has held {} for {}s; wait for it to finish, or stop it",
                path.display(),
                PATIENCE.as_secs()
            );
        }
        Ok(Lock { _file: file })
    }

    /// Takes the lock however long another process holds it, calling `waiting` once the wait
    /// has lasted a moment. Ctrl-C ends the wait along with the process, as long as SIGINT
    /// keeps its default action.
    pub fn wait(path: &Path, waiting: impl FnOnce()) -> Result<Lock> {
        let file = open(path)?;
        if !try_within(&file, path, MOMENT)? {
            waiting();
            file.lock()
                .with_context(|| format!("cannot lock {}", path.display()))?;
        }
        Ok(Lock { _file: file })
    }

    /// Takes the lock if no process holds it, without waiting.
    pub fn try_take(path: &Path) -> Result<Option<Lock>> {
        let file = open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Lock { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => {
                Err(e).with_context(|| format!("cannot lock {}", path.display()))
            }
        }
    }
}

fn open(path: &Path) -> Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))
}

/// Whether the lock on `file` was taken before `patience` ran out.
fn try_within(file: &File, path: &Path, patience: Duration) -> Result<bool> {
    let deadline = Instant::now() + patience;
    let mut pause = Duration::from_millis(1);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(true),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            Err(TryLockError::WouldBlock) => return Ok(false),
            Err(TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("cannot lock {}", path.display()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn holders_take_turns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let log = Arc::new(Mutex::new(Vec::new()));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let (path, log) = (path.clone(), Arc::clone(&log));
                thread::spawn(move || {
                    let _held = Lock::acquire(&path).unwrap();
                    log.lock().unwrap().push((i, "in"));
                    thread::sleep(Duration::from_millis(2));
                    log.lock().unwrap().push((i, "out"));
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let log = log.lock().unwrap();
        for pair in log.chunks(2) {
            assert_eq!(pair[0].0, pair[1].0);
        }
    }
}
