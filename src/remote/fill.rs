//! Downloading what a command needs of the file contents a fetch left on the remotes.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};

use super::fetch::get_object;
use super::graph::TRANSFERS;
use super::{missing_hint, open, url};
use crate::edits::withheld;
use crate::id::Id;
use crate::object::{Kind, List};
use crate::pool;
use crate::repo::Repo;
use crate::snapshot::Snapshot;

/// Downloads the chunks `files` need that are not stored here, trying each remote in turn.
pub fn fill(repo: &Repo, files: &Snapshot) -> Result<()> {
    let mut unfilled = fill_leaves(repo, files)?;
    let mut wanted: HashMap<Id, Vec<&String>> = HashMap::new();
    for (path, leaf) in files {
        if leaf.content.kind != Kind::List || unfilled.contains_key(path) {
            continue;
        }
        for (id, _) in List::decode(&repo.store.read(&leaf.content.id)?)?.chunks {
            if !repo.store.contains(&id) {
                wanted.entry(id).or_default().push(path);
            }
        }
    }
    for id in download_chunks(repo, wanted.keys().copied().collect())? {
        for path in &wanted[&id] {
            unfilled.insert((*path).clone(), files[*path]);
        }
    }
    explain(repo, unfilled)
}

/// Downloads the chunk lists of `files` that are not stored here.
pub fn fill_lists(repo: &Repo, files: &Snapshot) -> Result<()> {
    let lists: Snapshot = files
        .iter()
        .filter(|(_, leaf)| leaf.content.kind == Kind::List)
        .map(|(path, leaf)| (path.clone(), *leaf))
        .collect();
    let unfilled = fill_leaves(repo, &lists)?;
    explain(repo, unfilled)
}

/// Downloads the object each of `files` names when it is not stored here, its chunk list or
/// the file itself when it is one chunk, and returns the files no remote had it for.
fn fill_leaves(repo: &Repo, files: &Snapshot) -> Result<Snapshot> {
    let mut seen = HashSet::new();
    let missing = files
        .values()
        .map(|leaf| leaf.content.id)
        .filter(|id| seen.insert(*id) && !repo.store.contains(id))
        .collect();
    let lacking: HashSet<Id> = download_chunks(repo, missing)?.into_iter().collect();
    Ok(files
        .iter()
        .filter(|(_, leaf)| lacking.contains(&leaf.content.id))
        .map(|(path, leaf)| (path.clone(), *leaf))
        .collect())
}

/// Fails for `unfilled` when it is not empty, naming the runs whose uncommitted edits stayed on
/// the machine they ran on, and saying for the rest that no remote has them.
fn explain(repo: &Repo, unfilled: Snapshot) -> Result<()> {
    if unfilled.is_empty() {
        return Ok(());
    }
    let (mut lines, rest) = withheld(repo, unfilled)?;
    if !rest.is_empty() {
        lines.push(format!(
            "{} files are not stored here and no remote has them; add the remote that has them with `baros remote add`",
            rest.len()
        ));
    }
    bail!("{}", lines.join("\n"))
}

/// Downloads `missing`, trying each remote in turn, and returns what none of them has. When a
/// remote did not answer and something is still missing, that is an error instead, since the
/// remote that did not answer may be the one that has it.
pub(super) fn download_chunks(repo: &Repo, mut missing: Vec<Id>) -> Result<Vec<Id>> {
    if missing.is_empty() {
        return Ok(missing);
    }
    let config = repo.config()?;
    let mut names = config.names("remote", "url");
    names.sort_by_key(|n| *n != "origin");
    let mut unreachable = Vec::new();
    for name in names {
        let location = url(repo, name)?;
        let remote = match open(&location, missing_hint(&location)) {
            Ok(remote) => remote,
            Err(e) => {
                unreachable.push(format!("{name}: {e:#}"));
                continue;
            }
        };
        let found = pool::map(TRANSFERS, &missing, |id| {
            get_object(repo, remote.as_ref(), id)
        });
        let mut still = Vec::new();
        for (id, found) in missing.iter().zip(found) {
            if !found? {
                still.push(*id);
            }
        }
        missing = still;
        if missing.is_empty() {
            return Ok(missing);
        }
    }
    if !unreachable.is_empty() {
        bail!(
            "{} chunks are not stored here, and the remotes that could have them did not answer:\n  {}",
            missing.len(),
            unreachable.join("\n  ")
        );
    }
    Ok(missing)
}
