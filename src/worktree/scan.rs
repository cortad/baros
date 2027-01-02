use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use ignore::{DirEntry, WalkBuilder, WalkState};

use super::{IGNORE_FILE, Spec, covered, covers};
use crate::fs::TEMP_PREFIX;
use crate::index::Index;
use crate::output::clean;
use crate::pool;
use crate::repo::{DIR, Repo};

/// The files on disk under `specs`: everything the walk finds outside `.baros`, `.git` and what
/// `.barosignore` excludes, plus tracked files the ignore rules hide, which stay tracked. Both
/// are left out as files too, the pointers that git and `baros worktree add` leave in a working
/// tree, and so is any directory holding a `.baros` of its own: another repository, or another
/// working tree of this one. Files a killed baros left half written, which carry its temporary
/// prefix, are never listed.
pub(super) fn scan(
    repo: &Repo,
    index: &Index,
    specs: &[Spec],
) -> Result<BTreeMap<String, Metadata>> {
    let root = repo.root.clone();
    let filter_specs = specs.to_vec();
    let mut walk = WalkBuilder::new(&repo.root);
    walk.standard_filters(false)
        .add_custom_ignore_filename(IGNORE_FILE)
        .filter_entry(move |entry| {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(TEMP_PREFIX))
            {
                return false;
            }
            let Ok(rel) = entry.path().strip_prefix(&root) else {
                return false;
            };
            let Some(rel) = rel.to_str() else { return true };
            if matches!(entry.file_name().to_str(), Some(".git" | DIR)) {
                return false;
            }
            if rel.is_empty() {
                return true;
            }
            if entry.file_type().is_some_and(|t| t.is_dir())
                && fs::symlink_metadata(entry.path().join(DIR)).is_ok()
            {
                return false;
            }
            filter_specs
                .iter()
                .any(|s| covers(s, rel) || covers(rel, s))
        });
    let mut found: BTreeMap<String, Metadata> = if index.entries.len() < PARALLEL_FROM {
        walk.build()
            .filter_map(|entry| file(&repo.root, specs, entry).transpose())
            .collect::<Result<_>>()?
    } else {
        walk_all(&mut walk, &repo.root, specs)?
            .into_iter()
            .collect()
    };
    let hidden: Vec<&String> = index
        .entries
        .keys()
        .filter(|p| covered(specs, p) && !found.contains_key(*p))
        .collect();
    for path in hidden {
        if let Ok(meta) = fs::symlink_metadata(repo.root.join(path))
            && meta.is_file()
        {
            found.insert(path.clone(), meta);
        }
    }
    Ok(found)
}

/// How many tracked files make a working tree worth walking on every core. Below it the threads
/// cost more than they save: an idle walker thread sleeps a millisecond at a time.
const PARALLEL_FROM: usize = 1000;

/// Runs the walk on every core and returns the files it found under `specs`; the first error
/// stops it.
fn walk_all(
    walk: &mut WalkBuilder,
    root: &Path,
    specs: &[Spec],
) -> Result<Vec<(String, Metadata)>> {
    let files = Mutex::new(Vec::new());
    let failed = Mutex::new(None);
    walk.threads(pool::cores()).build_parallel().run(|| {
        Box::new(|entry| match file(root, specs, entry) {
            Ok(Some(found)) => {
                files.lock().unwrap().push(found);
                WalkState::Continue
            }
            Ok(None) => WalkState::Continue,
            Err(e) => {
                failed.lock().unwrap().get_or_insert(e);
                WalkState::Quit
            }
        })
    });
    match failed.into_inner().unwrap() {
        Some(e) => Err(e),
        None => Ok(files.into_inner().unwrap()),
    }
}

/// The path and metadata of a file the walk found under `specs`, or None for anything else.
fn file(
    root: &Path,
    specs: &[Spec],
    entry: Result<DirEntry, ignore::Error>,
) -> Result<Option<(String, Metadata)>> {
    let entry = entry?;
    if !entry.file_type().is_some_and(|t| t.is_file()) {
        return Ok(None);
    }
    let rel = entry
        .path()
        .strip_prefix(root)
        .context("walked outside the repository")?;
    let path = rel
        .to_str()
        .with_context(|| format!("{} is not a UTF-8 path", rel.display()))?;
    if !covered(specs, path) {
        return Ok(None);
    }
    Ok(Some((path.to_owned(), entry.metadata()?)))
}

/// The first directory on the way to `path` that is a symbolic link. Files below one are read
/// as they are, so a dataset moved to another disk and linked back stays tracked, but nothing
/// is ever written or deleted through it: that would change files outside the working tree.
fn linked_dir(root: &Path, path: &str) -> Option<PathBuf> {
    let (dir, _) = path.rsplit_once('/')?;
    first_link(root, dir).map(|link| root.join(link))
}

/// The first part of `path`, `path` itself included, that is a symbolic link.
fn first_link<'a>(root: &Path, path: &'a str) -> Option<&'a str> {
    let mut end = 0;
    for part in path.split('/') {
        end += part.len();
        let prefix = &path[..end];
        if fs::symlink_metadata(root.join(prefix)).is_ok_and(|m| m.file_type().is_symlink()) {
            return Some(prefix);
        }
        end += 1;
    }
    None
}

/// Why the walk finds no files at `path`, when a symbolic link is the reason: the walk never
/// follows one, so only files already tracked are read through it.
pub(super) fn behind_link(root: &Path, path: &str) -> Option<String> {
    let link = first_link(root, path)?;
    Some(if link == path {
        format!(
            "{} is a symbolic link, which baros does not follow",
            clean(path)
        )
    } else {
        format!(
            "{} is under {}, a symbolic link, and baros does not follow links to new files",
            clean(path),
            clean(link)
        )
    })
}

pub(super) fn refuse_links(root: &Path, path: &str) -> Result<()> {
    match linked_dir(root, path) {
        Some(link) => bail!(
            "{} is a symbolic link, and baros does not write or delete through links; to check out files under it, put the directory it points to in its place",
            clean(&link.display().to_string())
        ),
        None => Ok(()),
    }
}
