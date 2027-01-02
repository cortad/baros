use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

use anyhow::{Result, bail};

use crate::id::Id;
use crate::index::Index;
use crate::object::{Commit, FileRef, Kind, check_text};
use crate::repo::{Head, Repo};
use crate::snapshot::{Snapshot, write_tree};

/// Records the index as a new commit on top of HEAD. The lock is held from reading HEAD to
/// moving it, so commits from several processes in one repository queue up and none is lost.
pub fn commit(repo: &Repo, message: &str) -> Result<Id> {
    let message = &message.replace("\r\n", "\n");
    if message.trim().is_empty() {
        bail!("a commit needs a message (-m)");
    }
    check_text(message, true)?;
    let _lock = repo.lock()?;
    let index = Index::load(repo)?;
    let snapshot = index.snapshot();
    let parent = repo.head_commit()?;
    let unchanged = match parent {
        Some(parent) => repo.commit(&parent)?.tree == write_tree(&repo.store, &snapshot)?,
        None => snapshot.is_empty(),
    };
    if unchanged {
        bail!("nothing to commit (use `baros add` to stage files)");
    }
    let id = commit_snapshot(repo, &snapshot, parent.into_iter().collect(), message)?;
    match repo.head()? {
        Head::Branch(branch) => repo.write_ref(&format!("refs/heads/{branch}"), &id)?,
        Head::Detached(_) => repo.set_head(&Head::Detached(id))?,
    }
    Ok(id)
}

/// Stores `snapshot` as a commit with `parents` and returns it, moving no ref.
pub fn commit_snapshot(
    repo: &Repo,
    snapshot: &Snapshot,
    parents: Vec<Id>,
    message: &str,
) -> Result<Id> {
    let commit = Commit {
        tree: write_tree(&repo.store, snapshot)?,
        parents,
        author: repo.signature()?,
        message: message.to_owned(),
    };
    repo.store.write(&commit.encode())
}

/// The commits reachable from a start, each once, newest first by author time; of two with the
/// same time, the one reached first. With `first_parent` only the first parent of each commit
/// is followed: the branch's own line, without what merges brought in.
pub struct Ancestors<'a> {
    repo: &'a Repo,
    first_parent: bool,
    queue: BinaryHeap<(i64, Reverse<u64>, Id)>,
    pending: HashMap<Id, Commit>,
    seen: HashSet<Id>,
    reached: u64,
    failed: Option<anyhow::Error>,
}

impl<'a> Ancestors<'a> {
    pub fn new(repo: &'a Repo, start: Id, first_parent: bool) -> Ancestors<'a> {
        let mut walk = Ancestors {
            repo,
            first_parent,
            queue: BinaryHeap::new(),
            pending: HashMap::new(),
            seen: HashSet::new(),
            reached: 0,
            failed: None,
        };
        walk.reach(start);
        walk
    }

    fn reach(&mut self, id: Id) {
        if !self.seen.insert(id) {
            return;
        }
        match self.repo.commit(&id) {
            Ok(commit) => {
                self.queue
                    .push((commit.author.time, Reverse(self.reached), id));
                self.pending.insert(id, commit);
                self.reached += 1;
            }
            Err(e) => self.failed = self.failed.take().or(Some(e)),
        }
    }
}

impl Iterator for Ancestors<'_> {
    type Item = Result<(Id, Commit)>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(e) = self.failed.take() {
            return Some(Err(e));
        }
        let (_, _, id) = self.queue.pop()?;
        let commit = self.pending.remove(&id)?;
        let followed = if self.first_parent { 1 } else { usize::MAX };
        for &parent in commit.parents.iter().take(followed) {
            self.reach(parent);
        }
        Some(Ok((id, commit)))
    }
}

/// Every commit reachable from `tips` that is stored here. A fetch brings the whole history of
/// what it fetches, so a commit that is not here has no ancestors here either.
pub fn reachable(repo: &Repo, tips: impl IntoIterator<Item = Id>) -> Result<HashSet<Id>> {
    let mut seen = HashSet::new();
    let mut queue: VecDeque<Id> = tips.into_iter().collect();
    while let Some(id) = queue.pop_front() {
        if repo.store.contains(&id) && seen.insert(id) {
            queue.extend(repo.commit(&id)?.parents);
        }
    }
    Ok(seen)
}

pub fn is_ancestor(repo: &Repo, ancestor: &Id, of: &Id) -> Result<bool> {
    let mut queue = VecDeque::from([*of]);
    let mut seen = HashSet::new();
    while let Some(id) = queue.pop_front() {
        if id == *ancestor {
            return Ok(true);
        }
        if seen.insert(id) {
            queue.extend(repo.commit(&id)?.parents);
        }
    }
    Ok(false)
}

/// The chunks a file's content is made of.
pub fn chunks(repo: &Repo, content: &FileRef) -> Result<Vec<(Id, u64)>> {
    match content.kind {
        Kind::Blob => Ok(vec![(content.id, content.size)]),
        Kind::List => Ok(repo.list(&content.id)?.chunks),
        Kind::Tree => bail!("a tree is not a file"),
    }
}

/// How many bytes of `new` are chunks that `old` already has: what a new version of a file
/// cost to store, read from the two chunk lists without touching the bytes.
pub fn shared_bytes(repo: &Repo, old: &FileRef, new: &FileRef) -> Result<u64> {
    Ok(shared(&chunks(repo, old)?, &chunks(repo, new)?))
}

/// How many bytes of the chunks in `new` are also in `old`.
pub fn shared(old: &[(Id, u64)], new: &[(Id, u64)]) -> u64 {
    let before: HashSet<&Id> = old.iter().map(|(id, _)| id).collect();
    new.iter()
        .filter(|(id, _)| before.contains(id))
        .map(|(_, len)| len)
        .sum()
}
