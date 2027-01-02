//! Checking out some files of a version while HEAD and every other file stay as they are.

use std::collections::{BTreeSet, HashSet};

use anyhow::{Result, bail};

use super::checkout::{Local, Plan, apply};
use super::status::{Change, status};
use crate::index::Index;
use crate::output::clean;
use crate::repo::Repo;
use crate::snapshot::{Leaf, Snapshot};

/// Writes `files` to the working tree and stages them. A tracked file that stands where one of
/// them goes, as `a` does for `a/b`, is removed, and so are the tracked files inside a directory
/// that one of them replaces. Without `--force`, a file among those it writes or removes whose
/// bytes on disk differ from the index stops it, since the store holds them nowhere, and so
/// does an untracked file in the way, unless its bytes already match. A staged version is
/// replaced, as git does, since `add` stored it.
pub fn restore(repo: &Repo, files: &Snapshot, local: Local) -> Result<()> {
    let _tree = repo.lock_worktree()?;
    let status = status(repo)?;
    let current = Index::load(repo)?.snapshot();
    let removals = in_place_of(&current, files);
    let changed: HashSet<&String> = status.unstaged.iter().map(|(_, p)| p).collect();
    let writes: Vec<(&String, &Leaf)> = files
        .iter()
        .filter(|(p, leaf)| current.get(*p) != Some(leaf) || changed.contains(p))
        .collect();
    if local != Local::Discard {
        let edited: HashSet<&String> = status
            .unstaged
            .iter()
            .filter(|(change, _)| *change == Change::Modified)
            .map(|(_, path)| path)
            .collect();
        let touched = removals
            .iter()
            .copied()
            .chain(writes.iter().map(|&(p, _)| p));
        if let Some(path) = touched.filter(|p| edited.contains(p)).min() {
            bail!(
                "{} has changes not staged for commit; stage or commit them first, or pass --force to discard them",
                clean(path)
            );
        }
    }
    let plan = Plan {
        status: &status,
        current: &current,
        removals,
        writes,
    };
    let partway = || "the checkout stopped partway; run it again to finish it".to_owned();
    apply(repo, plan, local, partway, || Ok(()))
}

/// The tracked files that writing `files` replaces: a file where one of them needs a directory,
/// and the files inside a directory where one of them is a file.
fn in_place_of<'a>(current: &'a Snapshot, files: &Snapshot) -> Vec<&'a String> {
    let mut replaced = BTreeSet::new();
    for path in files.keys() {
        for (i, _) in path.match_indices('/') {
            if let Some((dir, _)) = current.get_key_value(&path[..i]) {
                replaced.insert(dir);
            }
        }
        let inside = format!("{path}/");
        replaced.extend(
            current
                .range(inside.clone()..)
                .map(|(p, _)| p)
                .take_while(|p| p.starts_with(&inside)),
        );
    }
    replaced.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::Id;
    use crate::object::{FileRef, Kind};

    fn snapshot(paths: &[&str]) -> Snapshot {
        let leaf = Leaf {
            content: FileRef {
                kind: Kind::Blob,
                id: Id::of(b""),
                size: 0,
            },
            exec: false,
        };
        paths.iter().map(|p| ((*p).to_owned(), leaf)).collect()
    }

    #[test]
    fn a_file_replaces_the_tracked_paths_it_clashes_with_and_no_others() {
        let current = snapshot(&["a", "b/c", "b/d/e", "b.txt", "bb/x", "keep"]);
        let files = snapshot(&["a/new", "b", "keep"]);
        assert_eq!(in_place_of(&current, &files), ["a", "b/c", "b/d/e"]);
    }
}
