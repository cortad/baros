use std::collections::{BTreeSet, HashSet, VecDeque};

use anyhow::{Context, Result, bail};

use crate::history::{commit_snapshot, is_ancestor, reachable};
use crate::id::Id;
use crate::remote::fill;
use crate::repo::{Head, Repo};
use crate::snapshot::{Snapshot, check_paths, flatten};
use crate::worktree::{self, Local};

pub enum Merged {
    UpToDate,
    FastForward(Id),
    Commit(Id),
}

/// Which version of a file both sides changed to keep.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Side {
    Ours,
    Theirs,
}

/// The branch HEAD names, which a merge or pull moves.
pub fn current_branch(repo: &Repo) -> Result<String> {
    match repo.head()? {
        Head::Branch(branch) => Ok(branch),
        Head::Detached(_) => bail!("HEAD is detached; switch to a branch first"),
    }
}

/// Brings `theirs` into `branch`, which HEAD names: nothing when it is already contained, a
/// fast-forward when the branch has no commits of its own, otherwise a merge commit.
pub fn merge_into_head(
    repo: &Repo,
    branch: &str,
    theirs: &Id,
    message: &str,
    prefer: Option<Side>,
) -> Result<Merged> {
    let Some(ours) = repo.head_commit()? else {
        fast_forward(repo, branch, None, theirs)?;
        return Ok(Merged::FastForward(*theirs));
    };
    if ours == *theirs || is_ancestor(repo, theirs, &ours)? {
        return Ok(Merged::UpToDate);
    }
    if is_ancestor(repo, &ours, theirs)? {
        fast_forward(repo, branch, Some(ours), theirs)?;
        return Ok(Merged::FastForward(*theirs));
    }
    merge(repo, branch, &ours, theirs, message, prefer).map(Merged::Commit)
}

/// Moves `branch`, which HEAD names, from `from` to `to` and checks out its files. Downloading
/// chunks can take minutes, so the branch is checked again before the working tree changes and
/// once more under the lock; a commit made meanwhile stops the move instead of being dropped.
pub fn fast_forward(repo: &Repo, branch: &str, from: Option<Id>, to: &Id) -> Result<()> {
    let name = format!("refs/heads/{branch}");
    let files = flatten(repo, &repo.commit(to)?.tree)?;
    fill(repo, &files)?;
    if repo.read_ref(&name)? != from {
        bail!("{branch} moved while this command ran; run it again");
    }
    worktree::checkout(repo, &files, Local::KeepForMerge, || {
        if repo.read_ref(&name)? != from {
            bail!("{}", moved_meanwhile(branch));
        }
        repo.write_ref(&name, to)
    })
}

/// What to do when the branch moved after the working tree was rewritten for it.
fn moved_meanwhile(branch: &str) -> String {
    format!(
        "{branch} moved while this command ran; `baros switch --force {branch}` puts its files back, then run the command again"
    )
}

/// A three-way merge file by file. A file changed on one side only takes that side; a file
/// both sides changed the same way is kept; a file both changed differently takes the side in
/// `prefer`, and without one stops the merge before anything is written. Weights and datasets
/// have no meaningful line merge, so baros never interleaves the bytes of two versions.
fn merge(
    repo: &Repo,
    branch: &str,
    ours: &Id,
    theirs: &Id,
    message: &str,
    prefer: Option<Side>,
) -> Result<Id> {
    let base = match merge_base(repo, ours, theirs)? {
        Some(base) => flatten(repo, &repo.commit(&base)?.tree)?,
        None => Snapshot::new(),
    };
    let mine = flatten(repo, &repo.commit(ours)?.tree)?;
    let other = flatten(repo, &repo.commit(theirs)?.tree)?;
    let paths: BTreeSet<&String> = mine.keys().chain(other.keys()).chain(base.keys()).collect();
    let mut merged = Snapshot::new();
    let mut conflicts = Vec::new();
    for path in paths {
        let (m, o, b) = (mine.get(path), other.get(path), base.get(path));
        let pick = match prefer {
            _ if m == o || o == b => m,
            _ if m == b => o,
            Some(Side::Ours) => m,
            Some(Side::Theirs) => o,
            None => {
                conflicts.push(path.as_str());
                continue;
            }
        };
        if let Some(leaf) = pick {
            merged.insert(path.clone(), *leaf);
        }
    }
    if !conflicts.is_empty() {
        bail!(
            "both sides changed these files; run the command again with --prefer ours or --prefer theirs:\n  {}",
            conflicts.join("\n  ")
        );
    }
    check_paths(&merged).context(
        "one side made this path a file and the other a directory; rename it on one branch and merge again",
    )?;
    repo.signature()?;
    fill(repo, &merged)?;
    let mut made = None;
    worktree::checkout(repo, &merged, Local::KeepForMerge, || {
        if repo.head_commit()? != Some(*ours) {
            bail!("{}", moved_meanwhile(branch));
        }
        let id = commit_snapshot(repo, &merged, vec![*ours, *theirs], message)?;
        repo.write_ref(&format!("refs/heads/{branch}"), &id)?;
        made = Some(id);
        Ok(())
    })?;
    made.context("the merge commit was not written")
}

/// A best common ancestor: one reachable from both sides that no other common ancestor
/// descends from. Taking the first common commit met breadth first is not enough, since after
/// criss-cross merges it can be an ancestor of a better base and the merge would then revert
/// changes both sides already had. When several are best, the one nearest to `ours` wins.
fn merge_base(repo: &Repo, ours: &Id, theirs: &Id) -> Result<Option<Id>> {
    let theirs_side = reachable(repo, [*theirs])?;
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    let mut queue = VecDeque::from([*ours]);
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id) {
            continue;
        }
        if theirs_side.contains(&id) {
            candidates.push(id);
        } else {
            queue.extend(repo.commit(&id)?.parents);
        }
    }
    let mut below = HashSet::new();
    for candidate in &candidates {
        for parent in repo.commit(candidate)?.parents {
            below.extend(reachable(repo, [parent])?);
        }
    }
    Ok(candidates.into_iter().find(|c| !below.contains(c)))
}
