use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::pool;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// How the name of every file baros writes before renaming it into place starts. A file that
/// still has it was left by a baros that was killed, and is never tracked or listed.
pub const TEMP_PREFIX: &str = ".baros-tmp-";

/// Creates a file in `dir` under a name no other writer holds, so it can be renamed into place
/// once complete. Processes on different hosts may share a pid; `create_new` settles the tie.
pub fn temp_file(dir: &Path) -> io::Result<(File, PathBuf)> {
    loop {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{TEMP_PREFIX}{}-{n}", process::id()));
        match File::create_new(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Every file below `root.join(prefix)`, as paths relative to `root` in sorted order, leaving out
/// the temporary files of writers that have not renamed theirs into place yet. A prefix that does
/// not exist holds nothing.
pub fn files_below(root: &Path, prefix: &str) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    let mut pending = vec![root.join(prefix)];
    while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                pending.push(path);
            } else if let Some(name) = path.strip_prefix(root).ok().and_then(|p| p.to_str())
                && !name.contains(TEMP_PREFIX)
            {
                out.push(name.to_owned());
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Replaces `target` with `bytes` so that readers see either the old file or the whole new one.
/// `durable` also waits until the bytes and the rename have reached the disk.
pub fn write_atomic(target: &Path, bytes: &[u8], durable: bool) -> io::Result<()> {
    write_then(target, bytes, durable, |tmp| fs::rename(tmp, target))
}

/// Creates `target` with `bytes`, whole or not at all, and leaves it as it is when it already
/// exists. Creates missing parent directories first. Nothing waits for the disk.
pub fn create_atomic_in(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let create = || {
        write_then(target, bytes, false, |tmp| {
            match fs::hard_link(tmp, target) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
                _ => fs::remove_file(tmp),
            }
        })
    };
    match create() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(target.parent().unwrap_or(Path::new(".")))?;
            create()
        }
        created => created,
    }
}

/// Writes `bytes` to a temporary file beside `target`, then hands its path to `place`.
fn write_then(
    target: &Path,
    bytes: &[u8],
    durable: bool,
    place: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let dir = target.parent().unwrap_or(Path::new("."));
    let (mut file, tmp) = temp_file(dir)?;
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
        .and_then(|()| place(&tmp));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written?;
    if durable {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Like [`write_atomic`], creating missing parent directories first. When `durable`, each
/// directory that holds a new one is synced too, up to the first that existed before.
pub fn write_atomic_in(target: &Path, bytes: &[u8], durable: bool) -> io::Result<()> {
    match write_atomic(target, bytes, durable) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let dir = target.parent().unwrap_or(Path::new("."));
            let existing = dir.ancestors().find(|d| d.is_dir()).map(Path::to_path_buf);
            fs::create_dir_all(dir)?;
            write_atomic(target, bytes, durable)?;
            if durable {
                for holder in dir.ancestors().skip(1) {
                    File::open(holder)?.sync_all()?;
                    if Some(holder) == existing.as_deref() {
                        break;
                    }
                }
            }
            Ok(())
        }
        written => written,
    }
}

/// Files written without waiting for the disk, made durable together before anything that
/// names them is written: one fsync per file on every core, then one per directory they were
/// renamed into. On Linux each file starts its writeback as soon as it is written, so most of
/// it is on the disk by the time its fsync comes. On macOS a plain fsync leaves the bytes in the
/// drive's cache; the full flush that `File::sync_all` does on the ref written afterwards
/// empties it for all of them at once.
#[derive(Default)]
pub struct Pending(Mutex<Vec<PathBuf>>);

impl Pending {
    pub fn push(&self, path: PathBuf) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(path);
    }

    /// Syncs every file pushed so far, then the directories that hold them and the ones above
    /// those, where a new fan-out directory may have been created. Paths stay listed until they
    /// are synced, so an error leaves them for the next flush.
    pub fn flush(&self) -> io::Result<()> {
        let files = std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()));
        if files.is_empty() {
            return Ok(());
        }
        let near: BTreeSet<&Path> = files.iter().filter_map(|f| f.parent()).collect();
        let above: BTreeSet<&Path> = near.iter().filter_map(|d| d.parent()).collect();
        let dirs: Vec<&Path> = near.into_iter().chain(above).collect();
        let synced = pool::map(pool::cores() * 4, &files, |path| fsync(&File::open(path)?))
            .into_iter()
            .chain(pool::map(pool::cores() * 4, &dirs, |dir| {
                fsync(&File::open(dir)?)
            }))
            .collect::<io::Result<()>>();
        if synced.is_err() {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend(files);
        }
        synced
    }
}

/// Asks the kernel to start writing `file` to disk now, so the flush that follows finds most of
/// it already there. Only Linux has the call; elsewhere the flush does all the waiting.
fn start_writeback(file: &File) {
    #[cfg(target_os = "linux")]
    // SAFETY: the descriptor stays open for the call, which only schedules writeback.
    unsafe {
        libc::sync_file_range(file.as_raw_fd(), 0, 0, libc::SYNC_FILE_RANGE_WRITE);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = file;
}

/// The bytes this user may still write to the filesystem that holds `dir`.
pub fn free_space(dir: &Path) -> io::Result<u64> {
    let dir = File::open(dir)?;
    // SAFETY: statvfs is plain old data, which fstatvfs fills in; a zeroed one is valid.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: the descriptor stays open for the call and `stat` outlives it.
    if unsafe { libc::fstatvfs(dir.as_raw_fd(), &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    #[allow(
        clippy::useless_conversion,
        reason = "the field types differ by platform"
    )]
    let (blocks, block_size) = (u64::from(stat.f_bavail), u64::from(stat.f_frsize));
    Ok(blocks.saturating_mul(block_size))
}

fn fsync(file: &File) -> io::Result<()> {
    // SAFETY: the descriptor stays open for as long as `file` is borrowed.
    if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
