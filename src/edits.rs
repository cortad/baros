//! A run's uncommitted edits: the tracked files it ran on whose content its version does not
//! hold. A file edited for one quick run can hold a credential nobody meant to commit, so a push
//! sends their tree entries only, and their content stays where the run was made until its
//! author names the run with `baros push --with-edits`.

use std::collections::HashSet;

use anyhow::Result;

use crate::compare::all_runs;
use crate::id::Id;
use crate::object::Run;
use crate::output::clean;
use crate::repo::Repo;
use crate::snapshot::{Leaf, Snapshot, find, flatten};
use crate::worktree::changes;

/// The files of `run`'s snapshot whose content its version does not hold at the same path,
/// less those whose content its outputs hold, since kept outputs are shared as they are.
pub fn edits(repo: &Repo, run: &Run) -> Result<Snapshot> {
    let snapshot = flatten(repo, &run.snapshot)?;
    let committed = match run.version {
        Some(version) => flatten(repo, &repo.commit(&version)?.tree)?,
        None => Snapshot::new(),
    };
    let outputs: HashSet<Id> = match run.output {
        Some(output) => changed(&flatten(repo, &repo.commit(&output)?.tree)?, &snapshot)
            .map(|(_, leaf)| leaf.content.id)
            .collect(),
        None => HashSet::new(),
    };
    Ok(changed(&snapshot, &committed)
        .filter(|(_, leaf)| !outputs.contains(&leaf.content.id))
        .map(|(path, leaf)| (path.clone(), *leaf))
        .collect())
}

/// Whether `run` started on files its version does not hold as they are: changes, staged or
/// not, that were never committed.
pub fn ran_on_edits(repo: &Repo, run: &Run) -> Result<bool> {
    match run.version {
        Some(version) => Ok(repo.commit(&version)?.tree != run.snapshot),
        None => Ok(false),
    }
}

/// The paths `run` started on that differ from its version: added, changed or deleted without
/// being committed.
pub fn uncommitted(repo: &Repo, run: &Run) -> Result<Vec<String>> {
    let Some(version) = run.version else {
        return Ok(Vec::new());
    };
    let tree = repo.commit(&version)?.tree;
    if tree == run.snapshot {
        return Ok(Vec::new());
    }
    let mut paths: Vec<String> = changes(&flatten(repo, &tree)?, &flatten(repo, &run.snapshot)?)
        .into_iter()
        .map(|(_, path)| path)
        .collect();
    paths.sort();
    Ok(paths)
}

fn changed<'a>(
    files: &'a Snapshot,
    base: &'a Snapshot,
) -> impl Iterator<Item = (&'a String, &'a Leaf)> {
    files
        .iter()
        .filter(|(path, leaf)| base.get(*path).map(|b| b.content) != Some(leaf.content))
}

/// Of `unfilled`, files no remote could supply, those that are uncommitted edits of a run here:
/// one line for each such run saying where its edits stayed and who can send them, and the
/// files that are no run's edits.
pub fn withheld(repo: &Repo, mut unfilled: Snapshot) -> Result<(Vec<String>, Snapshot)> {
    let mut lines = Vec::new();
    for run in all_runs(repo)? {
        if unfilled.is_empty() {
            break;
        }
        if !ran_on_any(repo, &run, &unfilled)? {
            continue;
        }
        let edited = edits(repo, &run)?;
        let paths: Vec<String> = unfilled
            .iter()
            .filter(|(path, leaf)| edited.get(*path).map(|e| e.content) == Some(leaf.content))
            .map(|(path, _)| path.clone())
            .collect();
        if !paths.is_empty() {
            unfilled.retain(|path, _| !paths.contains(path));
            lines.push(stayed(&run, &paths));
        }
    }
    Ok((lines, unfilled))
}

/// Whether `run` ran on any of `files` as they are, read path by path rather than flattening
/// every run's snapshot.
fn ran_on_any(repo: &Repo, run: &Run, files: &Snapshot) -> Result<bool> {
    for (path, leaf) in files {
        if find(repo, &run.snapshot, path)? == Some(leaf.content) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn stayed(run: &Run, paths: &[String]) -> String {
    format!(
        "run {} ran on uncommitted edits to {} that stayed on {}; {} can send them with `baros push --with-edits {}`",
        run.id,
        clean(&paths.join(", ")),
        clean(&run.host),
        clean(&run.author.name),
        run.id
    )
}
