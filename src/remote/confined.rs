//! Reads and writes under a directory remote's root that never follow a link. Each directory
//! below the root is opened relative to the one above it with `O_NOFOLLOW`, so a link another
//! user plants inside a shared remote can neither send a write outside it nor make a read wait
//! on a FIFO. The root is where the user pointed baros, and may itself be a link.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::Path;

use crate::fs::{start_writeback, temp_name};

const DIR: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

/// The bytes of the regular file at `key`, at most `limit + 1` of them, or `None` when there is
/// no such file.
pub fn read(root: &Path, key: &str, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let (parts, name) = split(key)?;
    let chain = match walk(root, key, &parts, false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        chain => chain?,
    };
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let file = match open_at(chain.holder(), &name, flags, 0) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file.map_err(|e| refused(e, key))?,
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(format!("{key} is not a regular file")));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// Replaces `key` with `bytes` so that readers see either the old file or the whole new one,
/// creating missing directories. `durable` also waits until the bytes, the rename and every
/// directory this call created have reached the disk.
pub fn write(root: &Path, key: &str, bytes: &[u8], durable: bool) -> io::Result<()> {
    let (parts, name) = split(key)?;
    let chain = walk(root, key, &parts, true)?;
    let dir = chain.holder();
    let (mut file, tmp) = temp_at(dir)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| {
            if durable {
                file.sync_all()
            } else {
                start_writeback(&file);
                Ok(())
            }
        })
        .and_then(|()| rename_at(dir, &tmp, &name));
    if written.is_err() {
        let _ = unlink_at(dir, &tmp);
    }
    written?;
    if durable {
        dir.sync_all()?;
        if let Some(first) = chain.made {
            for holder in &chain.dirs[first - 1..chain.dirs.len() - 1] {
                holder.sync_all()?;
            }
        }
    }
    Ok(())
}

/// Removes the entry at `key` itself, whatever it is but a directory.
pub fn remove(root: &Path, key: &str) -> io::Result<()> {
    let (parts, name) = split(key)?;
    let chain = walk(root, key, &parts, false)?;
    unlink_at(chain.holder(), &name)
}

/// The length of the regular file at `key`, or `None` when there is none or anything on the
/// way is a link.
pub fn file_len(root: &Path, key: &str) -> Option<u64> {
    let (parts, name) = split(key).ok()?;
    let chain = walk(root, key, &parts, false).ok()?;
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    let dir = chain.holder().as_raw_fd();
    // SAFETY: `name` is NUL-terminated, `dir` is open for the call, and fstatat fills `stat`
    // whenever it returns 0.
    let found = unsafe {
        libc::fstatat(
            dir,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        ) == 0
    };
    if !found {
        return None;
    }
    // SAFETY: fstatat succeeded, so `stat` is filled.
    let stat = unsafe { stat.assume_init() };
    (stat.st_mode & libc::S_IFMT == libc::S_IFREG).then_some(stat.st_size as u64)
}

/// The directories from the root down to the one holding a key.
struct Chain {
    dirs: Vec<File>,
    /// The index of the first directory this walk created.
    made: Option<usize>,
}

impl Chain {
    fn holder(&self) -> &File {
        self.dirs.last().expect("a chain starts at the root")
    }
}

/// `key` split into its directories and its file name. Keys are made by baros, so an empty,
/// `.` or `..` component means a bug or a hostile name, and is refused.
fn split(key: &str) -> io::Result<(Vec<CString>, CString)> {
    let mut parts = key
        .split('/')
        .map(|part| match part {
            "" | "." | ".." => None,
            _ => CString::new(part).ok(),
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("bad key {key:?}")))?;
    let name = parts.pop().expect("split yields at least one part");
    Ok((parts, name))
}

fn walk(root: &Path, key: &str, parts: &[CString], create: bool) -> io::Result<Chain> {
    let mut chain = Chain {
        dirs: vec![File::open(root)?],
        made: None,
    };
    for part in parts {
        let depth = chain.dirs.len();
        let here = &chain.dirs[depth - 1];
        let next = match open_at(here, part, DIR, 0) {
            Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                mkdir_at(here, part)?;
                chain.made.get_or_insert(depth);
                open_at(here, part, DIR, 0)
            }
            next => next,
        };
        chain.dirs.push(next.map_err(|e| refused(e, key))?);
    }
    Ok(chain)
}

/// Names the key when a component turned out to be a link, or a file where a directory was.
fn refused(error: io::Error, key: &str) -> io::Error {
    match error.raw_os_error() {
        Some(libc::ELOOP | libc::ENOTDIR) => io::Error::other(format!(
            "{key} leads through a link or a file inside the remote, and baros follows no links there"
        )),
        _ => error,
    }
}

fn temp_at(dir: &File) -> io::Result<(File, CString)> {
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    loop {
        let name = CString::new(temp_name()).expect("temp names hold no NUL");
        match open_at(dir, &name, flags, 0o666) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            file => return Ok((file?, name)),
        }
    }
}

fn open_at(dir: &File, name: &CStr, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
    // SAFETY: `name` is NUL-terminated and `dir` is open for the call.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, mode) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor that nothing else owns.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn mkdir_at(dir: &File, name: &CStr) -> io::Result<()> {
    // SAFETY: `name` is NUL-terminated and `dir` is open for the call.
    if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o777) } == 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        e if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        e => Err(e),
    }
}

fn rename_at(dir: &File, from: &CStr, to: &CStr) -> io::Result<()> {
    let fd = dir.as_raw_fd();
    // SAFETY: both names are NUL-terminated and `dir` is open for the call.
    if unsafe { libc::renameat(fd, from.as_ptr(), fd, to.as_ptr()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn unlink_at(dir: &File, name: &CStr) -> io::Result<()> {
    // SAFETY: `name` is NUL-terminated and `dir` is open for the call.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn a_fifo_or_a_link_at_a_key_is_refused_without_waiting() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), "outside").unwrap();
        fs::create_dir(root.path().join("refs")).unwrap();
        symlink(outside.path().join("secret"), root.path().join("refs/main")).unwrap();
        let fifo = CString::new(root.path().join("refs/fifo").to_str().unwrap()).unwrap();
        // SAFETY: `fifo` is a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);

        let error = read(root.path(), "refs/main", 64).unwrap_err().to_string();
        assert!(error.contains("follows no links"), "{error}");
        let error = read(root.path(), "refs/fifo", 64).unwrap_err().to_string();
        assert!(error.contains("not a regular file"), "{error}");
        assert_eq!(file_len(root.path(), "refs/main"), None);

        remove(root.path(), "refs/main").unwrap();
        assert_eq!(fs::read(outside.path().join("secret")).unwrap(), b"outside");
        assert!(split("refs/../x").is_err() && split("refs//x").is_err());
    }

    #[test]
    fn a_write_makes_the_directories_it_needs() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "refs/heads/team/main", b"id\n", true).unwrap();
        assert_eq!(
            read(root.path(), "refs/heads/team/main", 64)
                .unwrap()
                .unwrap(),
            b"id\n"
        );
        assert_eq!(file_len(root.path(), "refs/heads/team/main"), Some(3));
        assert_eq!(read(root.path(), "refs/tags/v1", 64).unwrap(), None);
    }
}
