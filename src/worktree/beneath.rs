//! Files of the working tree reached through directory descriptors, each directory opened from
//! the one above it without following a link. A directory swapped for a link after
//! `refuse_links` looked at it then fails to open, where a path would lead outside the tree.

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::fs::temp_name;

pub struct Dir(OwnedFd);

impl Dir {
    /// The root of the working tree, which may itself be reached through a link.
    pub fn open(root: &Path) -> io::Result<Dir> {
        open_dir(libc::AT_FDCWD, &c_name(root.as_os_str().as_bytes())?, 0)
    }

    /// The directory that holds `path`, relative to this one, and the name `path` has in it.
    /// With `create`, directories missing on the way are made.
    pub fn parent_of<'p>(&self, path: &'p str, create: bool) -> io::Result<(Dir, &'p str)> {
        let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
        let mut dir = Dir(self.0.try_clone()?);
        for part in dirs.split('/').filter(|p| !p.is_empty()) {
            dir = dir.child(part, create)?;
        }
        Ok((dir, name))
    }

    fn child(&self, name: &str, create: bool) -> io::Result<Dir> {
        let name = c_name(name.as_bytes())?;
        match open_dir(self.fd(), &name, libc::O_NOFOLLOW) {
            Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                // SAFETY: the descriptor is open and the name is a valid C string.
                let made = unsafe { libc::mkdirat(self.fd(), name.as_ptr(), 0o777) };
                if let Err(e) = check(made)
                    && e.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(e);
                }
                open_dir(self.fd(), &name, libc::O_NOFOLLOW)
            }
            opened => opened,
        }
    }

    /// Creates a file in this directory under a name no other writer holds, to be renamed into
    /// place once complete.
    pub fn temp_file(&self) -> io::Result<(File, String)> {
        let flags =
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        loop {
            let name = temp_name();
            let c = c_name(name.as_bytes())?;
            // SAFETY: the descriptor is open, the name is a valid C string, and a new file's
            // mode is passed as the variadic argument O_CREAT reads.
            let fd = unsafe { libc::openat(self.fd(), c.as_ptr(), flags, 0o666 as libc::c_uint) };
            match check(fd) {
                // SAFETY: openat returned a new descriptor that nothing else owns.
                Ok(()) => return Ok((unsafe { File::from_raw_fd(fd) }, name)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    pub fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (c_name(from.as_bytes())?, c_name(to.as_bytes())?);
        // SAFETY: the descriptor is open and both names are valid C strings.
        check(unsafe { libc::renameat(self.fd(), from.as_ptr(), self.fd(), to.as_ptr()) })
    }

    /// Removes the file, or with `dir` the empty directory, at `path` below this directory.
    pub fn remove(&self, path: &str, dir: bool) -> io::Result<()> {
        let (parent, name) = self.parent_of(path, false)?;
        let name = c_name(name.as_bytes())?;
        let flags = if dir { libc::AT_REMOVEDIR } else { 0 };
        // SAFETY: the descriptor is open and the name is a valid C string.
        check(unsafe { libc::unlinkat(parent.fd(), name.as_ptr(), flags) })
    }

    fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

fn open_dir(at: RawFd, name: &CString, flags: libc::c_int) -> io::Result<Dir> {
    let flags = flags | libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
    // SAFETY: `at` is open or AT_FDCWD and the name is a valid C string.
    let fd = unsafe { libc::openat(at, name.as_ptr(), flags) };
    check(fd)?;
    // SAFETY: openat returned a new descriptor that nothing else owns.
    Ok(Dir(unsafe { OwnedFd::from_raw_fd(fd) }))
}

fn c_name(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL in a path"))
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
