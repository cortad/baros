use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

const PATIENCE: Duration = Duration::from_secs(30);
const MOMENT: Duration = Duration::from_secs(1);

/// An advisory lock on one file, held for as long as the value lives. The kernel releases it
/// when the process exits, so a crashed writer never leaves a stale lock behind.
pub struct Lock {
    _file: File,
}

#[derive(Clone, Copy)]
enum Mode {
    Shared,
    Exclusive,
}

impl Lock {
    /// Takes the lock, or gives up once another process has held it for thirty seconds.
    pub fn acquire(path: &Path) -> Result<Lock> {
        Lock::within(path, PATIENCE).and_then(|lock| {
            lock.with_context(|| {
                format!(
                    "another baros process has held {} for {}s; wait for it to finish, or stop it",
                    path.display(),
                    PATIENCE.as_secs()
                )
            })
        })
    }

    /// Takes the lock for this process alone, or returns `None` once others have held it,
    /// shared or not, for `patience`.
    pub fn within(path: &Path, patience: Duration) -> Result<Option<Lock>> {
        let file = open(path)?;
        let taken = try_within(&file, path, Mode::Exclusive, patience)?;
        Ok(taken.then_some(Lock { _file: file }))
    }

    /// Takes the lock however long another process holds it, calling `waiting` once the wait
    /// has lasted a moment. Ctrl-C ends the wait along with the process, as long as SIGINT
    /// keeps its default action.
    pub fn wait(path: &Path, waiting: impl FnOnce()) -> Result<Lock> {
        wait(path, Mode::Exclusive, waiting)
    }

    /// Like [`Lock::wait`], sharing the lock with every other shared holder. `None` when the
    /// lock file is missing and this user may not create it, as in a repository they can
    /// only read.
    pub fn wait_shared(path: &Path, waiting: impl FnOnce()) -> Result<Option<Lock>> {
        match open_file(path) {
            Err(e) if is_denied(&e) => Ok(None),
            opened => {
                let file = opened.with_context(|| format!("cannot open {}", path.display()))?;
                wait_on(file, path, Mode::Shared, waiting).map(Some)
            }
        }
    }
}

fn wait(path: &Path, mode: Mode, waiting: impl FnOnce()) -> Result<Lock> {
    wait_on(open(path)?, path, mode, waiting)
}

fn wait_on(file: File, path: &Path, mode: Mode, waiting: impl FnOnce()) -> Result<Lock> {
    if !try_within(&file, path, mode, MOMENT)? {
        waiting();
        match mode {
            Mode::Shared => file.lock_shared(),
            Mode::Exclusive => file.lock(),
        }
        .with_context(|| format!("cannot lock {}", path.display()))?;
    }
    Ok(Lock { _file: file })
}

fn open(path: &Path) -> Result<File> {
    open_file(path).with_context(|| format!("cannot open {}", path.display()))
}

/// Opens the lock file, creating it when missing. A lock needs no write access, so a file
/// another user created in a shared repository is opened for reading.
fn open_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .or_else(|e| {
            if is_denied(&e) {
                File::open(path).map_err(|_| e)
            } else {
                Err(e)
            }
        })
}

fn is_denied(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    )
}

/// Whether the lock on `file` was taken before `patience` ran out.
fn try_within(file: &File, path: &Path, mode: Mode, patience: Duration) -> Result<bool> {
    let deadline = Instant::now() + patience;
    let mut pause = Duration::from_millis(1);
    loop {
        let tried = match mode {
            Mode::Shared => file.try_lock_shared(),
            Mode::Exclusive => file.try_lock(),
        };
        match tried {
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

    #[test]
    fn shared_holders_keep_an_exclusive_one_out_and_not_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let first = Lock::wait_shared(&path, || panic!("shared holders do not wait")).unwrap();
        let second = Lock::wait_shared(&path, || panic!("shared holders do not wait")).unwrap();
        assert!(first.is_some() && second.is_some());
        assert!(Lock::within(&path, Duration::ZERO).unwrap().is_none());
        drop((first, second));
        let alone = Lock::within(&path, Duration::ZERO).unwrap();
        assert!(alone.is_some());
    }
}
