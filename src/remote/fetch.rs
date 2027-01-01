use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::graph::{Node, TRANSFERS, children, object_key, parse_ref};
use super::{Remote, missing_hint, named, open, url};
use crate::history::reachable;
use crate::id::Id;
use crate::merge::{Merged, Side, fast_forward, merge_into_head};
use crate::object::{Kind, List, check_run_id};
use crate::pool;
use crate::repo::{Head, Repo, check_ref_name, clashes};
use crate::snapshot::Snapshot;

pub struct Fetched {
    pub remote: String,
    pub branches: Vec<(String, Option<Id>, Id)>,
    /// Branches the remote no longer lists whose tracking refs were in the way of this fetch and
    /// are gone, each with the commit it last named, which nothing here records any more.
    pub dropped: Vec<(String, Id)>,
    pub runs: usize,
    pub tags: usize,
    pub objects: usize,
    /// Refs that could not be stored here, such as a branch whose name clashes with another,
    /// each with why.
    pub skipped: Vec<(String, String)>,
}

/// Brings in the remote's branches, runs and tags with their history: commits, trees, chunk
/// lists and run records. File contents stay on the remote until a checkout needs them, so a
/// fetch costs the size of the history, whatever the size of the checkpoints in it.
pub fn fetch(repo: &Repo, remote_name: Option<&str>) -> Result<Fetched> {
    let name = named(repo, remote_name)?;
    let location = url(repo, &name)?;
    let remote = open(&location, missing_hint(&location))?;
    let keys = remote.list("refs/")?;
    let mut branches = Vec::new();
    let mut runs = Vec::new();
    let mut tags = Vec::new();
    for key in &keys {
        let missing_here = || -> Result<bool> { Ok(repo.read_ref(key)?.is_none()) };
        if let Some(branch) = key.strip_prefix("refs/heads/")
            && check_ref_name(branch).is_ok()
        {
            branches.push(branch.to_owned());
        } else if let Some(run) = key.strip_prefix("refs/runs/")
            && check_run_id(run).is_ok()
            && missing_here()?
        {
            runs.push(run.to_owned());
        } else if let Some(tag) = key.strip_prefix("refs/tags/")
            && check_ref_name(tag).is_ok()
            && missing_here()?
        {
            tags.push(tag.to_owned());
        }
    }
    let read_ref = |key: &String| -> Result<Option<Id>> {
        remote.get(key)?.map(|b| parse_ref(&b, key)).transpose()
    };
    let branch_keys: Vec<String> = branches.iter().map(|b| format!("refs/heads/{b}")).collect();
    let run_keys: Vec<String> = runs.iter().map(|r| format!("refs/runs/{r}")).collect();
    let tag_keys: Vec<String> = tags.iter().map(|t| format!("refs/tags/{t}")).collect();
    let branch_ids = pool::map(TRANSFERS, &branch_keys, read_ref);
    let run_ids = pool::map(TRANSFERS, &run_keys, read_ref);
    let tag_ids = pool::map(TRANSFERS, &tag_keys, read_ref);

    let mut roots = Vec::new();
    let mut updates: Vec<(String, Id)> = Vec::new();
    let mut moved = Vec::new();
    for (branch, id) in branches.iter().zip(branch_ids) {
        let Some(id) = id? else { continue };
        let tracking = format!("refs/remotes/{name}/{branch}");
        let before = repo.read_ref(&tracking)?;
        if before != Some(id) {
            roots.push((id, Node::Commit));
            updates.push((tracking, id));
            moved.push((branch.clone(), before, id));
        }
    }
    for ((key, id), node) in run_keys
        .iter()
        .zip(run_ids)
        .map(|(k, i)| ((k, i), Node::Run))
        .chain(
            tag_keys
                .iter()
                .zip(tag_ids)
                .map(|(k, i)| ((k, i), Node::Commit)),
        )
    {
        if let Some(id) = id? {
            roots.push((id, node));
            updates.push((key.clone(), id));
        }
    }

    let mut tips: Vec<Id> = Vec::new();
    for prefix in ["refs/heads", "refs/tags", "refs/remotes"] {
        tips.extend(repo.refs(prefix)?.into_iter().map(|(_, id)| id));
    }
    let complete = reachable(repo, tips)?;
    let objects = download(repo, remote.as_ref(), roots, &complete)?;

    repo.store.persist()?;
    let _lock = repo.lock()?;
    let dropped = drop_stale_tracking(repo, &name, &branches, &updates)?;
    let mut skipped: Vec<(String, String)> = Vec::new();
    let clashing = clashing(repo, &updates)?;
    for (key, id) in &updates {
        if let Some(why) = clashing.get(key) {
            skipped.push((key.clone(), why.clone()));
            continue;
        }
        let taken = !key.starts_with("refs/remotes/") && repo.read_ref(key)?.is_some();
        if taken {
            continue;
        }
        if let Err(e) = repo.write_ref(key, id) {
            skipped.push((key.clone(), format!("{e:#}")));
        }
    }
    let tracking = |branch: &str| format!("refs/remotes/{name}/{branch}");
    moved.retain(|(branch, _, _)| !skipped.iter().any(|(key, _)| *key == tracking(branch)));
    Ok(Fetched {
        remote: name,
        branches: moved,
        dropped,
        runs: runs.len(),
        tags: tags.len(),
        objects,
        skipped,
    })
}

/// Deletes each ref here that tracks a branch `remote` no longer lists and is in the way of a
/// ref this fetch brings in, as `dev` is once the remote has only `dev/x`, returning each
/// branch with the commit its ref named. Callers hold [`Repo::lock`].
fn drop_stale_tracking(
    repo: &Repo,
    remote: &str,
    listed: &[String],
    updates: &[(String, Id)],
) -> Result<Vec<(String, Id)>> {
    let prefix = format!("refs/remotes/{remote}");
    let listed: HashSet<&str> = listed.iter().map(String::as_str).collect();
    let mut dropped = Vec::new();
    for (key, id) in repo.refs(&prefix)? {
        let branch = &key[prefix.len() + 1..];
        let in_the_way = updates.iter().any(|(incoming, _)| clashes(&key, incoming));
        if in_the_way && !listed.contains(branch) {
            repo.delete_ref(&key)?;
            dropped.push((branch.to_owned(), id));
        }
    }
    Ok(dropped)
}

/// The refs of a fetch that cannot be written beside the refs here, or beside each other, with
/// why: a name that differs from another only in case, which a case-insensitive disk would write
/// onto the other's file, or one that is a directory of another. A ref this repository already
/// has keeps being updated; only the newcomer is left out.
fn clashing(repo: &Repo, updates: &[(String, Id)]) -> Result<HashMap<String, String>> {
    let mut here = HashSet::new();
    for prefix in ["refs/heads", "refs/tags", "refs/remotes"] {
        here.extend(repo.refs(prefix)?.into_iter().map(|(name, _)| name));
    }
    let mut folded: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for name in updates.iter().map(|(key, _)| key).chain(&here) {
        folded
            .entry(name.to_ascii_lowercase())
            .or_default()
            .push(name);
    }
    let mut clashes = HashMap::new();
    for (key, _) in updates.iter().filter(|(key, _)| !here.contains(key)) {
        let lower = key.to_ascii_lowercase();
        let inside = format!("{lower}/");
        let case = folded[&lower]
            .iter()
            .find(|name| **name != key)
            .map(|name| ("differs only in case from", *name));
        let above = lower
            .match_indices('/')
            .skip(2)
            .find_map(|(i, _)| folded.get(&lower[..i]))
            .map(|names| ("nests with", names[0]));
        let below = folded
            .range(inside.clone()..)
            .next()
            .filter(|(name, _)| name.starts_with(&inside))
            .map(|(_, names)| ("nests with", names[0]));
        if let Some((how, other)) = case.or(above).or(below) {
            clashes.insert(key.clone(), clash(key, how, other, here.contains(other)));
        }
    }
    Ok(clashes)
}

/// Why `key` is left out for `other`. Two branches of one remote can only be sorted out on the
/// remote, since no command here deletes a remote branch, and the next fetch drops the ref that
/// tracked the one removed.
fn clash(key: &str, how: &str, other: &str, other_here: bool) -> String {
    let Some((remote, branch, theirs)) = branches_of_one_remote(key, other) else {
        let place = if other_here { "here" } else { "on the remote" };
        return format!("{how} {other} {place}; rename or delete one of them to bring it in");
    };
    if other_here {
        format!(
            "{remote} has both {branch} and {theirs}, and {theirs} is already tracked here; remove {branch} from the remote to stop skipping it"
        )
    } else {
        format!(
            "{remote} has both {branch} and {theirs}; remove one of them from the remote to bring the other in"
        )
    }
}

/// The remote and the two branch names, when `key` and `other` track branches of one remote.
fn branches_of_one_remote<'a>(key: &'a str, other: &'a str) -> Option<(&'a str, &'a str, &'a str)> {
    let (remote, branch) = key.strip_prefix("refs/remotes/")?.split_once('/')?;
    let theirs = other
        .strip_prefix("refs/remotes/")?
        .strip_prefix(remote)?
        .strip_prefix('/')?;
    Some((remote, branch, theirs))
}

/// Downloads the structure below `roots`, level by level, in parallel: every commit, tree, list
/// and run record that is missing. Commits in `complete` already have all of theirs.
fn download(
    repo: &Repo,
    remote: &dyn Remote,
    roots: Vec<(Id, Node)>,
    complete: &HashSet<Id>,
) -> Result<usize> {
    let mut seen = HashSet::new();
    let mut level = roots;
    let mut count = 0;
    while !level.is_empty() {
        level.retain(|(id, node)| {
            *node != Node::Chunk && seen.insert(*id) && !complete.contains(id)
        });
        let missing: Vec<Id> = level
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| !repo.store.contains(id))
            .collect();
        for result in pool::map(TRANSFERS, &missing, |id| get_object(repo, remote, id)) {
            result?;
        }
        count += missing.len();
        let mut next = Vec::new();
        for (id, node) in &level {
            next.extend(children(repo, id, *node)?);
        }
        level = next;
    }
    Ok(count)
}

fn get_object(repo: &Repo, remote: &dyn Remote, id: &Id) -> Result<bool> {
    let Some(bytes) = remote.get(&object_key(id))? else {
        return Ok(false);
    };
    if Id::of(&bytes) != *id {
        bail!("the remote's copy of object {id} is corrupt");
    }
    repo.store.insert(id, &bytes)?;
    Ok(true)
}

/// Downloads the chunks `files` need that are not stored here, trying each remote in turn.
pub fn fill(repo: &Repo, files: &Snapshot) -> Result<()> {
    let mut missing = Vec::new();
    let mut seen = HashSet::new();
    for leaf in files.values() {
        let chunks = match leaf.content.kind {
            Kind::List => List::decode(&repo.store.read(&leaf.content.id)?)?
                .chunks
                .into_iter()
                .map(|(id, _)| id)
                .collect(),
            _ => vec![leaf.content.id],
        };
        missing.extend(
            chunks
                .into_iter()
                .filter(|id| seen.insert(*id) && !repo.store.contains(id)),
        );
    }
    download_chunks(repo, missing)
}

pub(super) fn download_chunks(repo: &Repo, mut missing: Vec<Id>) -> Result<()> {
    if missing.is_empty() {
        return Ok(());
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
            return Ok(());
        }
    }
    if !unreachable.is_empty() {
        bail!(
            "{} chunks are not stored here, and the remotes that could have them did not answer:\n  {}",
            missing.len(),
            unreachable.join("\n  ")
        );
    }
    bail!(
        "{} chunks are not stored here and no remote has them; add the remote that has them with `baros remote add`",
        missing.len()
    )
}

/// The second half of a pull: merges the remote's branch `theirs`, as `fetched` left it here,
/// into `branch`, which HEAD names.
pub fn merge_fetched(
    repo: &Repo,
    fetched: &Fetched,
    branch: &str,
    theirs: &str,
    prefer: Option<Side>,
) -> Result<Merged> {
    let name = &fetched.remote;
    let tracking = format!("refs/remotes/{name}/{theirs}");
    if let Some((_, why)) = fetched.skipped.iter().find(|(key, _)| *key == tracking) {
        bail!("cannot bring in {name}'s {theirs}: {why}");
    }
    let id = repo.read_ref(&tracking)?.with_context(|| {
        if theirs == branch {
            format!("{name} has no branch named {theirs}; `baros push` publishes it there")
        } else {
            format!("{name} has no branch named {theirs}")
        }
    })?;
    merge_into_head(
        repo,
        branch,
        &id,
        &format!("Merge {name}/{theirs} into {branch}"),
        prefer,
    )
}

/// Makes a new repository in `dest` from the remote at `url` and checks out its main branch,
/// or its first when it has no main, returning it with the refs its fetch skipped. A clone that
/// fails takes away what it made, so it can simply be run again.
pub fn clone(url: &str, dest: &Path) -> Result<(Repo, Vec<(String, String)>)> {
    let existed = dest.exists();
    if existed && dest.read_dir()?.next().is_some() {
        bail!("{} exists and is not empty", dest.display());
    }
    open(
        url,
        "check the location; `baros remote add` in an existing repository creates a remote",
    )?;
    std::fs::create_dir_all(dest)?;
    let cloned = clone_into(url, dest);
    if cloned.is_err()
        && let Err(e) = undo_clone(dest, existed)
    {
        eprintln!(
            "warning: could not remove the partial clone in {}: {e}",
            dest.display()
        );
    }
    cloned
}

/// Takes away what a failed clone made: the directory, or what is in it when it was there before.
fn undo_clone(dest: &Path, existed: bool) -> std::io::Result<()> {
    if !existed {
        return std::fs::remove_dir_all(dest);
    }
    for entry in std::fs::read_dir(dest)? {
        let path = entry?.path();
        if path.is_dir() && !path.is_symlink() {
            std::fs::remove_dir_all(path)?;
        } else {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn clone_into(url: &str, dest: &Path) -> Result<(Repo, Vec<(String, String)>)> {
    let repo = Repo::init(dest)?;
    let mut config = repo.config()?;
    config.set("remote.origin.url", url);
    config.save(&repo)?;
    let fetched = fetch(&repo, Some("origin"))?;
    if let Some((_, why)) = fetched
        .skipped
        .iter()
        .find(|(key, _)| key == "refs/remotes/origin/main")
    {
        bail!("cannot check out the remote's main: {why}");
    }
    let branches: Vec<&String> = fetched.branches.iter().map(|(b, _, _)| b).collect();
    let Some(branch) = branches
        .iter()
        .find(|b| b.as_str() == "main")
        .or(branches.first())
    else {
        return Ok((repo, fetched.skipped));
    };
    let tip = repo
        .read_ref(&format!("refs/remotes/origin/{branch}"))?
        .context("fetched branch has no ref")?;
    repo.set_head(&Head::Branch((*branch).clone()))?;
    fast_forward(&repo, branch, None, &tip)?;
    Ok((repo, fetched.skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spelling_already_tracked_keeps_updating() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let id = repo.store.write(b"x").unwrap();
        repo.write_ref("refs/remotes/o/main", &id).unwrap();
        repo.write_ref("refs/remotes/o/dev", &id).unwrap();
        repo.write_ref("refs/tags/v1", &id).unwrap();
        let updates: Vec<(String, Id)> = [
            "refs/remotes/o/main",
            "refs/remotes/o/Main",
            "refs/remotes/o/dev",
            "refs/remotes/o/dev/x",
            "refs/tags/V1",
            "refs/tags/v1/x",
            "refs/tags/new",
            "refs/tags/NEW",
        ]
        .map(|key| (key.to_owned(), id))
        .to_vec();
        let clashes = clashing(&repo, &updates).unwrap();
        assert!(clashes["refs/tags/V1"].starts_with("differs only in case from refs/tags/v1 here"));
        assert!(clashes["refs/tags/NEW"].contains("refs/tags/new on the remote"));
        assert_eq!(
            clashes["refs/remotes/o/dev/x"],
            "o has both dev/x and dev, and dev is already tracked here; remove dev/x from the remote to stop skipping it"
        );
        assert!(clashes["refs/remotes/o/Main"].starts_with("o has both Main and main, and main"));
        let mut skipped: Vec<String> = clashes.into_keys().collect();
        skipped.sort();
        assert_eq!(
            skipped,
            [
                "refs/remotes/o/Main",
                "refs/remotes/o/dev/x",
                "refs/tags/NEW",
                "refs/tags/V1",
                "refs/tags/new",
                "refs/tags/v1/x"
            ]
        );
    }

    #[test]
    fn a_branch_gone_from_the_remote_makes_way_for_the_one_in_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let id = repo.store.write(b"x").unwrap();
        repo.write_ref("refs/remotes/o/dev", &id).unwrap();
        repo.write_ref("refs/remotes/o/old", &id).unwrap();
        repo.write_ref("refs/remotes/o/main", &id).unwrap();
        let updates: Vec<(String, Id)> = ["refs/remotes/o/dev/x", "refs/remotes/o/Main"]
            .map(|key| (key.to_owned(), id))
            .to_vec();
        let listed = ["dev/x", "main", "Main"].map(str::to_owned);
        let dropped = drop_stale_tracking(&repo, "o", &listed, &updates).unwrap();
        assert_eq!(dropped, [("dev".to_owned(), id)]);
        assert_eq!(repo.read_ref("refs/remotes/o/dev").unwrap(), None);
        assert_eq!(repo.read_ref("refs/remotes/o/old").unwrap(), Some(id));
        assert_eq!(repo.read_ref("refs/remotes/o/main").unwrap(), Some(id));
        let skipped: Vec<String> = clashing(&repo, &updates).unwrap().into_keys().collect();
        assert_eq!(skipped, ["refs/remotes/o/Main"]);
        assert!(repo.write_ref("refs/remotes/o/dev/x", &id).is_ok());
    }
}
