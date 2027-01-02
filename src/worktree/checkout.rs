use std::collections::HashSet;
use std::fs::{self, File, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::beneath::Dir;
use super::hash;
use super::scan::refuse_links;
use super::status::{Status, status};
use crate::chunk;
use crate::index::{Entry, Index, Stat, is_exec};
use crate::object::{FileRef, Kind};
use crate::output::clean;
use crate::pool;
use crate::repo::{Head, Repo};
use crate::snapshot::{Leaf, Snapshot};

/// What a checkout does with changes it would lose.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Local {
    /// Refuse while tracked files have changes or a file the target writes is in the way,
    /// pointing at `--force`, as `switch` and `checkout` do.
    Keep,
    /// Refuse the same way for a merge or a pull, which have no `--force`.
    KeepForMerge,
    /// Discard them, as `--force` asks.
    Discard,
}

impl Local {
    fn refusal(self) -> &'static str {
        match self {
            Local::KeepForMerge => "commit them first (see `baros status`)",
            _ => "commit them first, or pass --force to discard them",
        }
    }

    fn in_the_way(self) -> &'static str {
        match self {
            Local::KeepForMerge => "move it aside first",
            _ => "move it aside, or pass --force",
        }
    }

    fn partway(self, repo: &Repo) -> String {
        match (self, repo.head()) {
            (Local::KeepForMerge, Ok(Head::Branch(branch))) => {
                format!(
                    "the checkout stopped partway; `baros switch --force {branch}` puts the files back as the branch has them, then run this again"
                )
            }
            (Local::Discard, _) => {
                "the checkout stopped partway; run it again to finish it".to_owned()
            }
            _ => "the checkout stopped partway; run it again with --force to finish it".to_owned(),
        }
    }
}

/// Makes the working tree and the index hold `target`, writing only the files that differ.
/// Nothing on disk is lost unless `local` says so: changes to tracked files stop it, and so
/// does any file in the way of the target, untracked or ignored, unless its bytes already
/// match, and any file that changes after it was looked at. `then` runs under the same lock
/// that writes the index, so HEAD or a branch moves together with the files and no other writer
/// sees one without the other.
pub fn checkout(
    repo: &Repo,
    target: &Snapshot,
    local: Local,
    then: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let _tree = repo.lock_worktree()?;
    let status = status(repo)?;
    let keep = local != Local::Discard;
    if keep && !status.is_clean() {
        bail!("your working tree has changes; {}", local.refusal());
    }
    let index = Index::load(repo)?;
    let current = index.snapshot();
    let removals: Vec<&String> = current
        .keys()
        .filter(|p| !target.contains_key(*p))
        .collect();
    let changed: HashSet<&String> = status.unstaged.iter().map(|(_, p)| p).collect();
    let mut writes: Vec<(&String, &Leaf)> = target
        .iter()
        .filter(|(p, leaf)| current.get(*p) != Some(leaf) || changed.contains(p))
        .collect();
    let way = in_the_way(repo, &writes, &current, &removals, local)?;
    let kept: HashSet<&str> = way.kept.iter().map(|(path, _)| path.as_str()).collect();
    writes.retain(|(path, _)| !kept.contains(path.as_str()));
    for path in removals
        .iter()
        .copied()
        .chain(writes.iter().map(|&(p, _)| p))
    {
        refuse_links(&repo.root, path)?;
    }
    let unchanged = |path: &str| -> Result<()> {
        if keep && !as_seen(repo, &status, path)? {
            bail!(
                "{} changed during the checkout; look at it, then run the command again",
                clean(path)
            );
        }
        Ok(())
    };
    for path in &removals {
        unchanged(path)?;
    }

    let root = Dir::open(&repo.root).context("cannot open the working tree")?;
    for path in removals {
        match root.remove(path, false) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("cannot remove {path}"));
            }
            _ => prune_empty_dirs(&root, path),
        }
    }
    for path in &way.replaced {
        root.remove(path, false)
            .with_context(|| format!("cannot remove {path}"))?;
    }
    for dir in &way.emptied {
        remove_empty_tree(&repo.root.join(dir)).with_context(|| format!("cannot remove {dir}"))?;
    }
    let write = |&(path, leaf): &(&String, &Leaf), workers| {
        unchanged(path)?;
        write_file(repo, &root, &leaf.content, leaf.exec, path, workers)
            .with_context(|| format!("cannot write {path}"))
    };
    // Files go on every core at once, and the cores left over go to the chunks of chunked files:
    // a lone checkpoint gets every core, and many chunked files get one each, as before.
    let chunked = writes
        .iter()
        .filter(|(_, leaf)| leaf.content.kind == Kind::List)
        .count();
    let per_file = (pool::cores() / chunked.max(1)).max(1);
    let written = pool::map(pool::cores(), &writes, |w| write(w, per_file));

    repo.store.persist()?;
    let _lock = repo.lock()?;
    let mut next = Index::load(repo)?;
    next.entries.retain(|p, _| target.contains_key(p));
    for (path, stat) in &way.kept {
        next.entries.insert(
            path.clone(),
            Entry {
                leaf: target[path],
                stat: *stat,
            },
        );
    }
    let mut failed = None;
    for (&(path, leaf), result) in writes.iter().zip(written) {
        match result {
            Ok(stat) => {
                next.entries
                    .insert(path.clone(), Entry { leaf: *leaf, stat });
            }
            Err(e) => failed = failed.or(Some(e)),
        }
    }
    if let Some(e) = failed {
        next.save(repo)?;
        return Err(e.context(local.partway(repo)));
    }
    next.save(repo)?;
    then()
}

/// Whether a file is as `status` saw it: the same stat data, or still absent.
fn as_seen(repo: &Repo, status: &Status, path: &str) -> Result<bool> {
    let now = match fs::symlink_metadata(repo.root.join(path)) {
        Ok(meta) => Some(Stat::of(&meta)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            None
        }
        Err(e) => return Err(e).with_context(|| format!("cannot read {path}")),
    };
    Ok(now.as_ref() == status.seen.get(path))
}

/// What stands where the target puts its files.
struct Way {
    /// Untracked files that already hold what the target puts there, with the stat data read
    /// before they were hashed. They stay as they are and the index takes them over.
    kept: Vec<(String, Stat)>,
    /// Untracked files that `--force` replaces: at a path the target writes, or at a directory
    /// on the way to one.
    replaced: Vec<String>,
    /// Directories at a path the target writes a file to, which hold nothing once the tracked
    /// files in them are removed.
    emptied: Vec<String>,
}

/// Finds what is in the way of the files a checkout writes. Without `--force` an untracked file
/// in the way stops the checkout; a directory that holds files the checkout does not remove
/// always does, since nothing can replace it without losing them.
fn in_the_way(
    repo: &Repo,
    writes: &[(&String, &Leaf)],
    current: &Snapshot,
    removals: &[&String],
    local: Local,
) -> Result<Way> {
    let removed: HashSet<&str> = removals.iter().map(|p| p.as_str()).collect();
    let mut way = Way {
        kept: Vec::new(),
        replaced: Vec::new(),
        emptied: Vec::new(),
    };
    let mut checked = HashSet::new();
    for &(path, leaf) in writes {
        let mut blocker = None;
        for (i, _) in path.match_indices('/') {
            let dir = &path[..i];
            if !checked.insert(dir) {
                continue;
            }
            match fs::symlink_metadata(repo.root.join(dir)) {
                Ok(meta) if meta.is_dir() || meta.file_type().is_symlink() => {}
                Ok(_) if removed.contains(dir) => {}
                Ok(_) => {
                    blocker = Some(dir.to_owned());
                    break;
                }
                Err(_) => break,
            }
        }
        match fs::symlink_metadata(repo.root.join(path)) {
            _ if blocker.is_some() => {}
            Ok(meta) if meta.is_dir() => {
                if !holds_only(&repo.root, path, &removed)? {
                    bail!(
                        "{} is a directory of files this version does not track; move it aside",
                        clean(path)
                    );
                }
                way.emptied.push(path.clone());
            }
            Ok(_) if current.contains_key(path) => {}
            Ok(meta) if meta.is_file() => {
                if is_exec(&meta) == leaf.exec && hash(repo, path)? == leaf.content {
                    way.kept.push((path.clone(), Stat::of(&meta)));
                } else {
                    blocker = Some(path.clone());
                }
            }
            Ok(_) => blocker = Some(path.clone()),
            Err(_) => {}
        }
        if let Some(blocker) = blocker {
            if local != Local::Discard {
                bail!(
                    "{} is not tracked and would be overwritten; {}",
                    clean(&blocker),
                    local.in_the_way()
                );
            }
            way.replaced.push(blocker);
        }
    }
    way.replaced.sort();
    way.replaced.dedup();
    Ok(way)
}

/// Whether every file under `dir` is one the checkout removes, so the directory goes with them.
fn holds_only(root: &Path, dir: &str, removed: &HashSet<&str>) -> Result<bool> {
    for entry in fs::read_dir(root.join(dir)).with_context(|| format!("cannot read {dir}"))? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Ok(false);
        };
        let path = format!("{dir}/{name}");
        let gone = if entry.file_type()?.is_dir() {
            holds_only(root, &path, removed)?
        } else {
            removed.contains(path.as_str())
        };
        if !gone {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Removes `dir` and the empty directories inside it. A file anywhere inside stops it, since a
/// removal left there a moment ago means another writer put it there.
fn remove_empty_tree(dir: &Path) -> io::Result<()> {
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    remove_empty_tree(&entry.path())?;
                }
            }
            fs::remove_dir(dir)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Writes one file of the working tree from the store, the chunks of a chunked one on up to
/// `workers` threads. The file is made and renamed through the descriptors of its directories,
/// so a directory swapped for a link after the check fails the write instead of following it.
fn write_file(
    repo: &Repo,
    root: &Dir,
    content: &FileRef,
    exec: bool,
    path: &str,
    workers: usize,
) -> Result<Stat> {
    refuse_links(&repo.root, path)?;
    let (dir, name) = root.parent_of(path, true)?;
    let (mut file, tmp) = dir.temp_file()?;
    let written = (|| -> Result<()> {
        match content.kind {
            Kind::Blob => {
                let bytes = repo.store.read(&content.id)?;
                if bytes.len() as u64 != content.size {
                    bail!(
                        "{} holds {} bytes for a file of {}",
                        content.id.short(),
                        bytes.len(),
                        content.size
                    );
                }
                file.write_all(&bytes)?;
            }
            Kind::List => write_chunks(repo, content, &file, workers)?,
            Kind::Tree => bail!("a tree is not a file"),
        }
        if exec {
            let mode = file.metadata()?.permissions().mode();
            file.set_permissions(Permissions::from_mode(mode | (mode & 0o444) >> 2))?;
        }
        dir.rename(&tmp, name)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = dir.remove(&tmp, false);
    }
    written?;
    Ok(Stat::of(&file.metadata()?))
}

/// Writes the chunks of a chunked file at their offsets on up to `workers` threads, each chunk
/// checked against its hash as it is read. Workers take every n-th chunk, so the writes move
/// through the file together.
fn write_chunks(repo: &Repo, content: &FileRef, file: &File, workers: usize) -> Result<()> {
    let list = repo.list(&content.id)?;
    let mut placed = Vec::with_capacity(list.chunks.len());
    let mut end: u64 = 0;
    for (id, len) in list.chunks {
        placed.push((id, end, len));
        end = end.checked_add(len).with_context(|| {
            format!("{} lists more bytes than a file holds", content.id.short())
        })?;
    }
    if end != content.size {
        bail!(
            "{} lists {end} bytes of chunks for a file of {}",
            content.id.short(),
            content.size
        );
    }
    file.set_len(end)?;
    let workers = workers.clamp(1, placed.len().max(1));
    let shares: Vec<usize> = (0..workers).collect();
    pool::map(workers, &shares, |&first| -> Result<()> {
        let mut buf = Vec::with_capacity(chunk::MAX_SIZE);
        for &(id, at, len) in placed.iter().skip(first).step_by(workers) {
            repo.store.read_into(&id, &mut buf)?;
            if buf.len() as u64 != len {
                bail!("chunk {} is not the size its list gives", id.short());
            }
            file.write_all_at(&buf, at)?;
        }
        Ok(())
    })
    .into_iter()
    .collect()
}

fn prune_empty_dirs(root: &Dir, removed: &str) {
    let mut path = removed;
    while let Some((dir, _)) = path.rsplit_once('/') {
        if root.remove(dir, true).is_err() {
            break;
        }
        path = dir;
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{CStr, CString};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[test]
    fn a_file_whose_size_disagrees_with_its_chunks_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let bytes: Vec<u8> = (0..8 << 20)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        let mut content =
            chunk::digest(&bytes[..], |id, chunk| repo.store.insert(id, chunk)).unwrap();
        assert_eq!(content.kind, Kind::List);
        content.size += 1;
        let root = Dir::open(dir.path()).unwrap();
        let refused = write_file(&repo, &root, &content, false, "model.bin", 2).unwrap_err();
        assert!(
            format!("{refused:#}").contains("bytes of chunks for a file of"),
            "{refused:#}"
        );
        assert!(!dir.path().join("model.bin").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_single_chunk_file_whose_size_disagrees_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let content = FileRef {
            kind: Kind::Blob,
            id: repo.store.write(&[0; 1000]).unwrap(),
            size: 7,
        };
        let root = Dir::open(dir.path()).unwrap();
        let refused = write_file(&repo, &root, &content, false, "weights.bin", 1).unwrap_err();
        assert!(
            format!("{refused:#}").contains("holds 1000 bytes for a file of 7"),
            "{refused:#}"
        );
        assert!(!dir.path().join("weights.bin").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// Swaps two entries of a directory with one rename each time, so that `d` is at every
    /// moment either the directory or the link, never missing.
    fn exchange(a: &CStr, b: &CStr) {
        // SAFETY: both names are valid C strings.
        #[cfg(target_os = "macos")]
        unsafe {
            libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP);
        }
        // SAFETY: both names are valid C strings.
        #[cfg(target_os = "linux")]
        unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_EXCHANGE,
            );
        }
    }

    /// Another local user swapping a directory of the working tree for a link to their own
    /// directory while a checkout writes into it, as fast as the kernel allows.
    #[test]
    fn a_directory_swapped_for_a_link_mid_checkout_sends_nothing_outside() {
        let dir = tempfile::tempdir().unwrap();
        let (tree, outside) = (dir.path().join("tree"), dir.path().join("outside"));
        fs::create_dir_all(tree.join("d")).unwrap();
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("l")).unwrap();
        let repo = Repo::init(&tree).unwrap();
        let root = Dir::open(&tree).unwrap();
        let content = FileRef {
            kind: Kind::Blob,
            id: repo.store.write(b"x\n").unwrap(),
            size: 2,
        };

        let stop = AtomicBool::new(false);
        let (d, l) = (c_path(&tree.join("d")), c_path(&tree.join("l")));
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    exchange(&d, &l);
                }
            });
            for i in 0..3000 {
                let _ = write_file(&repo, &root, &content, false, &format!("d/f{i}"), 1);
            }
            stop.store(true, Ordering::Relaxed);
        });
        let escaped: Vec<_> = fs::read_dir(&outside)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(escaped.is_empty(), "written outside the tree: {escaped:?}");
    }

    #[test]
    fn nothing_is_removed_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let (tree, outside) = (dir.path().join("tree"), dir.path().join("outside"));
        fs::create_dir_all(&tree).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), "mine\n").unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("d")).unwrap();
        let root = Dir::open(&tree).unwrap();
        assert!(root.remove("d/keep.txt", false).is_err());
        prune_empty_dirs(&root, "d/keep.txt");
        assert!(outside.join("keep.txt").exists());
    }

    fn c_path(path: &Path) -> CString {
        CString::new(path.as_os_str().as_encoded_bytes()).unwrap()
    }
}
