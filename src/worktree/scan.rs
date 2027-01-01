use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ignore::WalkBuilder;

use super::{IGNORE_FILE, Spec, covered, covers};
use crate::fs::TEMP_PREFIX;
use crate::index::Index;
use crate::output::clean;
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
    let walker = WalkBuilder::new(&repo.root)
        .standard_filters(false)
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
        })
        .build();
    let mut found = BTreeMap::new();
    for entry in walker {
        let entry = entry?;
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(&repo.root)
            .context("walked outside the repository")?;
        let path = rel
            .to_str()
            .with_context(|| format!("{} is not a UTF-8 path", rel.display()))?;
        if covered(specs, path) {
            found.insert(path.to_owned(), entry.metadata()?);
        }
    }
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
