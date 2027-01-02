use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::os::unix::fs::{DirEntryExt, MetadataExt};
use std::path::Path;

use anyhow::{Result, bail};

use super::scan::scan;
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

/// Stages the files under `given`: changed files are chunked and stored on every core, files
/// that are gone leave the index. The working-tree lock is held from start to end, so another
/// `add`, a checkout or the snapshot a run takes in the same tree waits until this one is done.
/// The lock on the index is taken only to merge the result.
pub fn add(repo: &Repo, given: &[Spec]) -> Result<Added> {
    let _tree = repo.lock_worktree()?;
    let before = Index::load(repo)?;
    let (specs, found) = scan_given(repo, &before, given)?;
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
    let mut removed = 0;
    for (path, was) in &before.entries {
        let gone = covered(&specs, path)
            && !found.contains_key(path)
            && leaf(&index, path) == Some(was.leaf)
            && fs::symlink_metadata(repo.root.join(path)).is_err();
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

type Found = BTreeMap<String, Metadata>;

/// The paths `add` was given and the files under them. A path that matches nothing is taken
/// the way its directories list it, when the disk opens it under both spellings.
fn scan_given(repo: &Repo, index: &Index, given: &[Spec]) -> Result<(Vec<Spec>, Found)> {
    let matched = |spec: &str, found: &Found| {
        spec.is_empty()
            || found.keys().any(|p| covers(spec, p))
            || index.entries.keys().any(|p| covers(spec, p))
    };
    let mut specs = given.to_vec();
    let mut found = scan(repo, index, &specs)?;
    let mut respelled = false;
    for spec in specs.iter_mut().filter(|spec| !matched(spec, &found)) {
        if let Some(listed) = listed_spelling(&repo.root, spec) {
            *spec = listed;
            respelled = true;
        }
    }
    if respelled {
        found = scan(repo, index, &specs)?;
    }
    if let Some(spec) = specs.iter().find(|spec| !matched(spec, &found)) {
        bail!("{}", unmatched(repo, spec));
    }
    Ok((specs, found))
}

/// The spelling its directories list for `path`, when that differs from the one given and the
/// disk still opens it, as a volume that ignores case or Unicode normalization does: `café`
/// typed in NFC for a file saved in NFD on macOS. None when it is listed as given, when it does
/// not exist, or when several entries of one directory share the file it opens.
fn listed_spelling(root: &Path, path: &str) -> Option<String> {
    let mut dir = root.to_path_buf();
    let mut listed = Vec::new();
    for part in path.split('/') {
        let ino = fs::symlink_metadata(dir.join(part)).ok()?.ino();
        let mut same = Vec::new();
        for entry in fs::read_dir(&dir).ok()? {
            let entry = entry.ok()?;
            if entry.file_name() == part {
                same = vec![entry.file_name()];
                break;
            }
            if entry.ino() == ino {
                same.push(entry.file_name());
            }
        }
        let [name] = &same[..] else { return None };
        listed.push(name.to_str()?.to_owned());
        dir.push(name);
    }
    let listed = listed.join("/");
    (listed != path).then_some(listed)
}

/// Why a path given to `add` matched nothing.
fn unmatched(repo: &Repo, spec: &str) -> String {
    let shown = clean(spec);
    match fs::symlink_metadata(repo.root.join(spec)) {
        Ok(meta) if meta.file_type().is_symlink() => {
            format!("{shown} is a symbolic link, which baros does not track")
        }
        Ok(_) => format!("{shown} is ignored by {}", super::IGNORE_FILE),
        Err(_) => format!("{shown} did not match any files"),
    }
}
