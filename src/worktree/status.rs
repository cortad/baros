use std::collections::BTreeMap;
use std::fs::{File, Metadata};
use std::io::ErrorKind;

use anyhow::{Context, Result};

use super::scan::scan;
use crate::chunk;
use crate::index::{Index, Stat, is_exec};
use crate::object::FileRef;
use crate::pool;
use crate::repo::Repo;
use crate::snapshot::{Leaf, Snapshot, flatten, tree_id};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    Added,
    Modified,
    Deleted,
}

#[derive(Default, Debug)]
pub struct Status {
    /// Differences between the last commit and the index.
    pub staged: Vec<(Change, String)>,
    /// Differences between the index and the files on disk.
    pub unstaged: Vec<(Change, String)>,
    pub untracked: Vec<String>,
    /// Tracked files that changed on disk but that this user may not read, so whether their
    /// contents changed is unknown.
    pub unreadable: Vec<String>,
    /// The stat data of every file seen on disk, tracked or not, for telling later whether it
    /// changed since.
    pub seen: BTreeMap<String, Stat>,
}

impl Status {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty() && self.unreadable.is_empty()
    }
}

enum Seen {
    Same,
    Refreshed(Stat, FileRef),
    Modified,
    Untracked,
    Unreadable,
}

pub fn status(repo: &Repo) -> Result<Status> {
    let index = Index::load(repo)?;
    let found = scan(repo, &index, &[String::new()])?;
    let files: Vec<(&String, &Metadata)> = found.iter().collect();
    let seen = pool::map(pool::cores(), &files, |&(path, meta)| -> Result<Seen> {
        let Some(entry) = index.entries.get(path) else {
            return Ok(Seen::Untracked);
        };
        let stat = Stat::of(meta);
        if entry.leaf.exec != is_exec(meta) {
            return Ok(Seen::Modified);
        }
        if index.is_fresh(entry, &stat) {
            return Ok(Seen::Same);
        }
        let content = match File::open(repo.root.join(path)) {
            Ok(file) => chunk::digest(file, |_, _| Ok(()))?,
            Err(e) if e.kind() == ErrorKind::PermissionDenied => return Ok(Seen::Unreadable),
            Err(e) => return Err(e).with_context(|| format!("cannot read {path}")),
        };
        Ok(if content == entry.leaf.content {
            Seen::Refreshed(stat, content)
        } else {
            Seen::Modified
        })
    });

    let mut status = Status {
        seen: found
            .iter()
            .map(|(path, meta)| (path.clone(), Stat::of(meta)))
            .collect(),
        ..Status::default()
    };
    let mut refreshed = Vec::new();
    for (&(path, _), seen) in files.iter().zip(seen) {
        match seen? {
            Seen::Same => {}
            Seen::Refreshed(stat, content) => refreshed.push((path.clone(), stat, content)),
            Seen::Modified => status.unstaged.push((Change::Modified, path.clone())),
            Seen::Untracked => status.untracked.push(path.clone()),
            Seen::Unreadable => status.unreadable.push(path.clone()),
        }
    }
    for path in index.entries.keys().filter(|p| !found.contains_key(*p)) {
        status.unstaged.push((Change::Deleted, path.clone()));
    }
    status.unstaged.sort_by(|a, b| a.1.cmp(&b.1));

    status.staged = staged(repo, &index)?;
    if !refreshed.is_empty() {
        remember_stats(repo, &refreshed)?;
    }
    Ok(status)
}

/// What the index changes from the last commit. An index that still holds exactly the last
/// commit's tree, as it does after a commit or a checkout, is found out from the ids alone,
/// without reading a tree.
fn staged(repo: &Repo, index: &Index) -> Result<Vec<(Change, String)>> {
    let Some(head) = repo.head_commit()? else {
        return Ok(changes(&Snapshot::new(), &index.snapshot()));
    };
    let tree = repo.commit(&head)?.tree;
    let files: Vec<(&str, Leaf)> = index
        .entries
        .iter()
        .map(|(path, entry)| (path.as_str(), entry.leaf))
        .collect();
    if tree_id(&files).ok() == Some(tree) {
        return Ok(Vec::new());
    }
    Ok(changes(&flatten(repo, &tree)?, &index.snapshot()))
}

/// Saves stat data for files that were hashed and found unchanged, so the next command can
/// skip them. Entries another process restaged in the meantime are left alone.
fn remember_stats(repo: &Repo, refreshed: &[(String, Stat, FileRef)]) -> Result<()> {
    let _lock = repo.lock()?;
    let mut index = Index::load(repo)?;
    for (path, stat, content) in refreshed {
        if let Some(entry) = index
            .entries
            .get_mut(path)
            .filter(|e| e.leaf.content == *content)
        {
            entry.stat = *stat;
        }
    }
    index.save(repo)
}

/// What changed from `old` to `new`, path by path, in path order.
pub fn changes(old: &Snapshot, new: &Snapshot) -> Vec<(Change, String)> {
    let mut out: Vec<(Change, String)> = new
        .iter()
        .filter_map(|(path, leaf)| match old.get(path) {
            None => Some((Change::Added, path.clone())),
            Some(before) if before != leaf => Some((Change::Modified, path.clone())),
            Some(_) => None,
        })
        .collect();
    out.extend(
        old.keys()
            .filter(|p| !new.contains_key(*p))
            .map(|p| (Change::Deleted, p.clone())),
    );
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}
