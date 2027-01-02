use std::collections::BTreeMap;
use std::error::Error;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow, bail};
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
    let entry = entry.map_err(|e| unreadable(root, e))?;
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

/// What the walk says when it cannot read part of the tree: the path once, relative to the
/// root, the system's reason, and how to leave it out. The walk's own text names the absolute
/// path twice.
fn unreadable(root: &Path, e: ignore::Error) -> anyhow::Error {
    let (Some(path), Some(io)) = (error_path(&e), e.io_error()) else {
        return e.into();
    };
    let shown = path
        .strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string();
    anyhow!(
        "cannot read {}: {}; to leave it out, list it in {IGNORE_FILE}",
        clean(&shown),
        os_reason(io)
    )
}

/// The system's own words for an error, found below the layers that wrap it with a path.
fn os_reason(io: &io::Error) -> String {
    let mut cause: Option<&(dyn Error + 'static)> = Some(io);
    while let Some(e) = cause {
        let as_io = e.downcast_ref::<io::Error>();
        if let Some(code) = as_io.and_then(io::Error::raw_os_error) {
            return io::Error::from_raw_os_error(code).to_string();
        }
        cause = match as_io.and_then(io::Error::get_ref) {
            Some(inner) => Some(inner),
            None => e.source(),
        };
    }
    io.kind().to_string()
}

fn error_path(e: &ignore::Error) -> Option<&Path> {
    match e {
        ignore::Error::WithPath { path, .. } => Some(path),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
            error_path(err)
        }
        _ => None,
    }
}

/// The first directory on the way to `path` that is a symbolic link. Files below one are read
/// as they are, so a dataset moved to another disk and linked back stays tracked, but nothing
/// is ever written or deleted through it: that would change files outside the working tree.
fn linked_dir(root: &Path, path: &str) -> Option<PathBuf> {
    let mut dir = root.to_path_buf();
    let parts: Vec<&str> = path.split('/').collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        dir.push(part);
        if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Some(dir);
        }
    }
    None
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
