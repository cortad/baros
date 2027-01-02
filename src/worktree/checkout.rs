use std::collections::HashSet;
use std::fs::{self, File, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt};
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::hash;
use super::scan::refuse_links;
use super::status::{Status, status};
use crate::chunk;
use crate::fs::{free_space, temp_file};
use crate::index::{Entry, Index, Stat, is_exec};
use crate::object::{FileRef, Kind};
use crate::output::{clean, size};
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
    let free = free_space(&repo.root).context("cannot tell how much space the disk has free")?;
    let gone: Vec<&String> = removals.iter().copied().chain(&way.replaced).collect();
    check_space(&repo.root, &writes, &gone, free)?;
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

    for path in removals {
        let full = repo.root.join(path);
        match fs::remove_file(&full) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("cannot remove {path}"));
            }
            _ => prune_empty_dirs(&repo.root, &full),
        }
    }
    for path in &way.replaced {
        fs::remove_file(repo.root.join(path)).with_context(|| format!("cannot remove {path}"))?;
    }
    for dir in &way.emptied {
        remove_empty_tree(&repo.root.join(dir)).with_context(|| format!("cannot remove {dir}"))?;
    }
    let write = |&(path, leaf): &(&String, &Leaf), workers| {
        unchanged(path)?;
        write_file(repo, &leaf.content, leaf.exec, path, workers)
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

/// Refuses a checkout whose files add up to more than the disk has free, before anything is
/// removed or written. The files in `gone` are removed before the first write, so the blocks
/// they hold count as free. Files the checkout replaces do not: each is written in full beside
/// its old version, which holds its space until the rename.
fn check_space(
    root: &Path,
    writes: &[(&String, &Leaf)],
    gone: &[&String],
    free: u64,
) -> Result<()> {
    let need = writes
        .iter()
        .fold(0u64, |sum, (_, leaf)| sum.saturating_add(leaf.content.size));
    let freed = gone
        .iter()
        .fold(0u64, |sum, path| sum.saturating_add(freed(root, path)));
    let room = free.saturating_add(freed);
    if need > room {
        let counting = if freed > 0 {
            format!(", {} counting the files it removes", size(room))
        } else {
            String::new()
        };
        bail!(
            "this checkout writes {} and the disk has {} free{counting}; make room, then run it again",
            size(need),
            size(free)
        );
    }
    Ok(())
}

/// The space removing `path` gives back: the blocks of a regular file that no other link keeps.
fn freed(root: &Path, path: &str) -> u64 {
    match fs::symlink_metadata(root.join(path)) {
        Ok(meta) if meta.is_file() && meta.nlink() == 1 => meta.blocks().saturating_mul(512),
        _ => 0,
    }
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
/// `workers` threads.
pub fn write_file(
    repo: &Repo,
    content: &FileRef,
    exec: bool,
    path: &str,
    workers: usize,
) -> Result<Stat> {
    refuse_links(&repo.root, path)?;
    let dest = repo.root.join(path);
    let dir = dest
        .parent()
        .context("a file has a parent directory")?
        .to_path_buf();
    fs::create_dir_all(&dir)?;
    let (mut file, tmp) = temp_file(&dir)?;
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
        fs::rename(&tmp, &dest)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written?;
    Ok(Stat::of(&fs::metadata(&dest)?))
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

fn prune_empty_dirs(root: &Path, removed: &Path) {
    let mut dir = removed.parent();
    while let Some(d) = dir.filter(|d| *d != root) {
        if fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

#[cfg(test)]
mod tests {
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
        let refused = write_file(&repo, &content, false, "model.bin", 2).unwrap_err();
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
        let refused = write_file(&repo, &content, false, "weights.bin", 1).unwrap_err();
        assert!(
            format!("{refused:#}").contains("holds 1000 bytes for a file of 7"),
            "{refused:#}"
        );
        assert!(!dir.path().join("weights.bin").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// Checks a checkout that writes `new.bin` of 1 MiB while removing `old.bin`, which holds
    /// 1 MiB, with 256 KiB free on the disk.
    fn fits_removing_old(root: &Path) -> Result<()> {
        let leaf = Leaf {
            content: FileRef {
                kind: Kind::Blob,
                id: crate::id::Id::of(b"new"),
                size: 1 << 20,
            },
            exec: false,
        };
        let (new, old) = ("new.bin".to_owned(), "old.bin".to_owned());
        check_space(root, &[(&new, &leaf)], &[&old], 256 << 10)
    }

    #[test]
    fn a_checkout_counts_the_space_its_removals_free() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.bin"), vec![1; 1 << 20]).unwrap();
        fits_removing_old(dir.path()).unwrap();
    }

    #[test]
    fn a_removal_another_link_keeps_frees_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.bin"), vec![1; 1 << 20]).unwrap();
        fs::hard_link(dir.path().join("old.bin"), dir.path().join("backup.bin")).unwrap();
        let refused = fits_removing_old(dir.path()).unwrap_err().to_string();
        assert!(
            refused.contains("writes 1.0 MiB and the disk has 256 KiB free;"),
            "{refused}"
        );
    }

    #[test]
    fn a_sparse_removal_frees_only_the_blocks_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let old = File::create(dir.path().join("old.bin")).unwrap();
        old.set_len(1 << 30).unwrap();
        old.write_all_at(&[1; 4096], 0).unwrap();
        let refused = fits_removing_old(dir.path()).unwrap_err().to_string();
        assert!(
            refused.contains("counting the files it removes"),
            "{refused}"
        );
    }
}
