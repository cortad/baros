//! The working tree: which files are on disk, how they differ from the index and the last
//! commit, staging them, and writing a version back.

mod add;
mod checkout;
mod scan;
mod status;

use std::collections::{HashMap, HashSet};
use std::fs::{File, Metadata};
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result, bail};

pub use add::add;
pub use checkout::{Local, checkout};
pub use status::{Change, changes, status};

use crate::chunk;
use crate::id::Id;
use crate::index::{Entry, Index, Stat, is_exec};
use crate::object::{FileRef, Kind, check_name};
use crate::pool;
use crate::repo::{DIR, Repo};
use crate::snapshot::{Leaf, Snapshot};

pub const IGNORE_FILE: &str = ".barosignore";

/// A repository-relative path, or `""` for the whole tree, that a command is limited to.
pub type Spec = String;

/// The chunks of each file that spans several, by the id of its chunk list, for files hashed
/// without being stored.
pub type Lists = HashMap<Id, Vec<(Id, u64)>>;

fn covers(spec: &str, path: &str) -> bool {
    spec.is_empty()
        || path == spec
        || (path.starts_with(spec) && path.as_bytes()[spec.len()] == b'/')
}

fn covered(specs: &[Spec], path: &str) -> bool {
    specs.iter().any(|spec| covers(spec, path))
}

/// Hashes a file without storing it.
fn hash(repo: &Repo, path: &str) -> Result<FileRef> {
    let file = File::open(repo.root.join(path)).with_context(|| format!("cannot read {path}"))?;
    chunk::digest(file, |_, _| Ok(()))
}

/// Whether a new version of a large file may be stored as deltas against the one before: yes
/// unless `core.deltas` is `false`.
fn deltas(repo: &Repo) -> Result<bool> {
    match repo.config()?.get("core.deltas") {
        None | Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(other) => bail!("core.deltas is true or false, not {other:?}"),
    }
}

/// Chunks and stores a file, refusing it if it changed while it was read: a checkpoint that
/// a trainer is still writing would otherwise be committed torn. Its path must be one that a
/// tree can hold and every checkout can write back. The chunks of a large file may be kept as
/// deltas against `was`, its previous version, when the store holds it.
fn store(repo: &Repo, path: &str, before: &Metadata, was: Option<FileRef>) -> Result<FileRef> {
    for part in path.split('/') {
        check_name(part).with_context(|| format!("cannot track {}", crate::output::clean(path)))?;
    }
    let mut file =
        File::open(repo.root.join(path)).with_context(|| format!("cannot read {path}"))?;
    let large = |size: u64| size >= chunk::MIN_SIZE as u64;
    let mut previous = was
        .filter(|was| large(was.size) && large(before.len()))
        .and_then(|was| repo.store.previous(was).ok());
    let content = chunk::digest_at(&mut file, |id, bytes, at| match (at, &mut previous) {
        (Some(at), Some(previous)) => repo.store.insert_against(id, bytes, at, previous),
        _ => repo.store.insert(id, bytes),
    })
    .with_context(|| format!("cannot store {path}"))?;
    let (was, now) = (Stat::of(before), Stat::of(&file.metadata()?));
    if (was.size, was.mtime, was.ctime) != (now.size, now.mtime, now.ctime)
        || content.size != now.size
    {
        bail!("{path} changed while it was read; add it again once it is written");
    }
    Ok(content)
}

/// Stores the files under `specs` as they are on disk, tracked or not, without touching the
/// index: the outputs a run was asked to keep.
pub fn stored(repo: &Repo, specs: &[Spec]) -> Result<Snapshot> {
    let index = Index::load(repo)?;
    let found = scan::scan(repo, &index, specs)?;
    if found.is_empty() {
        if let Some(why) = specs
            .iter()
            .find_map(|spec| scan::behind_link(&repo.root, spec))
        {
            bail!("{why}");
        }
        bail!(
            "none of the outputs {} exist",
            crate::output::clean(&specs.join(", "))
        );
    }
    let deltas = deltas(repo)?;
    let files: Vec<(&String, &Metadata)> = found.iter().collect();
    let leaves = pool::map(pool::cores(), &files, |&(path, meta)| -> Result<Leaf> {
        let was = index
            .entries
            .get(path)
            .map(|e| e.leaf.content)
            .filter(|_| deltas);
        Ok(Leaf {
            content: store(repo, path, meta, was)?,
            exec: is_exec(meta),
        })
    });
    files
        .iter()
        .zip(leaves)
        .map(|(&(path, _), leaf)| Ok((path.clone(), leaf?)))
        .collect()
}

/// The tracked files as they are on disk right now, edits included, without touching the index:
/// what a run actually ran on. Files the index does not know stay out, as they would from a
/// commit. Changed files are stored, so the run can point at them.
pub fn current(repo: &Repo) -> Result<Snapshot> {
    let deltas = deltas(repo)?;
    current_with(repo, |path, meta, was| {
        store(repo, path, meta, deltas.then_some(was))
    })
}

/// Like [`current`], for looking only: changed files are hashed and nothing is stored. The
/// chunk lists of the ones that span several chunks come back beside the snapshot.
pub fn current_unstored(repo: &Repo) -> Result<(Snapshot, Lists)> {
    let lists = Mutex::new(Lists::new());
    let snapshot = current_with(repo, |path, _, _| {
        let file =
            File::open(repo.root.join(path)).with_context(|| format!("cannot read {path}"))?;
        let mut pieces = Vec::new();
        let content = chunk::digest(file, |id, bytes| {
            pieces.push((*id, bytes.len() as u64));
            Ok(())
        })?;
        if content.kind == Kind::List {
            pieces.pop();
            lists
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(content.id, pieces);
        }
        Ok(content)
    })?;
    Ok((
        snapshot,
        lists.into_inner().unwrap_or_else(|e| e.into_inner()),
    ))
}

fn current_with(
    repo: &Repo,
    digest: impl Fn(&str, &Metadata, FileRef) -> Result<FileRef> + Sync,
) -> Result<Snapshot> {
    let _tree = repo.lock_worktree()?;
    let index = Index::load(repo)?;
    let found = scan::scan(repo, &index, &[String::new()])?;
    let tracked: Vec<(&String, &Entry)> = index
        .entries
        .iter()
        .filter(|(p, _)| found.contains_key(*p))
        .collect();
    let leaves = pool::map(pool::cores(), &tracked, |&(path, entry)| -> Result<Leaf> {
        let meta = &found[path];
        if index.is_fresh(entry, &Stat::of(meta)) && entry.leaf.exec == is_exec(meta) {
            return Ok(entry.leaf);
        }
        Ok(Leaf {
            content: digest(path, meta, entry.leaf.content)?,
            exec: is_exec(meta),
        })
    });
    tracked
        .iter()
        .zip(leaves)
        .map(|(&(path, _), leaf)| Ok((path.clone(), leaf?)))
        .collect()
}

/// Repository-relative paths for command-line arguments given relative to `cwd`.
pub fn specs(repo: &Repo, cwd: &Path, args: &[String]) -> Result<Vec<Spec>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for arg in args {
        let abs = std::path::absolute(cwd.join(arg))?;
        let mut parts: Vec<&str> = Vec::new();
        for part in abs
            .strip_prefix(&repo.root)
            .with_context(|| format!("{arg} is outside the repository"))?
            .iter()
        {
            match part
                .to_str()
                .with_context(|| format!("{arg} is not a UTF-8 path"))?
            {
                "." => {}
                ".." => {
                    parts
                        .pop()
                        .with_context(|| format!("{arg} is outside the repository"))?;
                }
                part => parts.push(part),
            }
        }
        let spec = parts.join("/");
        if spec.split('/').next() == Some(DIR) {
            bail!("{arg} is inside the repository's own directory");
        }
        if seen.insert(spec.clone()) {
            out.push(spec);
        }
    }
    Ok(out)
}
