use std::fs::{self, Metadata};

use anyhow::{Result, bail};

use super::scan::{Remotes, scan};
use super::{Spec, covered, covers, deltas, store};
use crate::index::{Entry, Index, Stat, is_exec};
use crate::output::clean;
use crate::pool;
use crate::repo::Repo;
use crate::snapshot::{Leaf, MAX_FILES};

pub struct Added {
    pub files: usize,
    pub bytes: u64,
    pub removed: usize,
    /// Files another process staged while this one was hashing them, left as it staged them.
    pub restaged: Vec<String>,
}

/// Stages the files under `specs`: changed files are chunked and stored on every core, files
/// that are gone leave the index. The working-tree lock is held from start to end, so another
/// `add`, a checkout or the snapshot a run takes in the same tree waits until this one is done.
/// The lock on the index is taken only to merge the result.
pub fn add(repo: &Repo, specs: &[Spec]) -> Result<Added> {
    let _tree = repo.lock_worktree()?;
    let before = Index::load(repo)?;
    let found = scan(repo, &before, specs)?;
    for spec in specs.iter().filter(|spec| !spec.is_empty()) {
        if !found.keys().any(|p| covers(spec, p)) && !before.entries.keys().any(|p| covers(spec, p))
        {
            bail!("{}", unmatched(repo, spec));
        }
    }
    let stale: Vec<(&String, &Metadata)> = found
        .iter()
        .filter(|(path, meta)| {
            !before.entries.get(*path).is_some_and(|e| {
                before.is_fresh(e, &Stat::of(meta)) && e.leaf.exec == is_exec(meta)
            })
        })
        .collect();
    let deltas = deltas(repo)?;
    let stored = pool::map(
        pool::cores(),
        &stale,
        |&(path, meta)| -> Result<(String, Entry)> {
            let was = before
                .entries
                .get(path)
                .map(|e| e.leaf.content)
                .filter(|_| deltas);
            let content = store(repo, path, meta, was)?;
            Ok((
                path.clone(),
                Entry {
                    leaf: Leaf {
                        content,
                        exec: is_exec(meta),
                    },
                    stat: Stat::of(meta),
                },
            ))
        },
    );

    repo.store.persist()?;
    let _lock = repo.lock()?;
    let mut index = Index::load(repo)?;
    let leaf = |index: &Index, path: &str| index.entries.get(path).map(|e| e.leaf);
    let mut remotes = Remotes::default();
    let mut removed = 0;
    for (path, was) in &before.entries {
        // A remote's files leave the index but stay on disk: they were never the project's.
        let gone = covered(specs, path)
            && !found.contains_key(path)
            && leaf(&index, path) == Some(was.leaf)
            && (fs::symlink_metadata(repo.root.join(path)).is_err()
                || remotes.holding(&repo.root, path).is_some());
        if gone {
            index.entries.remove(path);
            removed += 1;
        }
    }
    let (mut files, mut bytes, mut restaged) = (0, 0, Vec::new());
    for result in stored {
        let (path, entry) = result?;
        if leaf(&index, &path) != leaf(&before, &path) {
            restaged.push(path);
            continue;
        }
        files += 1;
        bytes += entry.leaf.content.size;
        let mut parent = path.as_str();
        while let Some((up, _)) = parent.rsplit_once('/') {
            index.entries.remove(up);
            parent = up;
        }
        let inside = format!("{path}/");
        index.entries.retain(|p, _| !p.starts_with(&inside));
        index.entries.insert(path, entry);
    }
    if index.entries.len() > MAX_FILES {
        bail!("a version can hold at most {MAX_FILES} files; pack small files into shards");
    }
    index.save(repo)?;
    Ok(Added {
        files,
        bytes,
        removed,
        restaged,
    })
}

/// Why a path given to `add` matched nothing.
fn unmatched(repo: &Repo, spec: &str) -> String {
    let shown = clean(spec);
    if let Some(remote) = Remotes::default().holding(&repo.root, &format!("{spec}/")) {
        return format!(
            "{shown} is in the remote at {}, whose files baros does not track",
            clean(remote)
        );
    }
    match fs::symlink_metadata(repo.root.join(spec)) {
        Ok(meta) if meta.file_type().is_symlink() => {
            format!("{shown} is a symbolic link, which baros does not track")
        }
        Ok(_) => format!("{shown} is ignored by {}", super::IGNORE_FILE),
        Err(_) => format!("{shown} did not match any files"),
    }
}
