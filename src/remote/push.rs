use std::collections::HashSet;

use anyhow::{Context, Result, bail};

use super::fetch::download_chunks;
use super::graph::{Node, TRANSFERS, children, names, object_key, parse_ref};
use super::{Remote, missing_hint, named, open, url};
use crate::history::{is_ancestor, reachable};
use crate::id::Id;
use crate::pool;
use crate::repo::{Head, Repo, check_ref_name, clashes};

pub struct Pushed {
    pub objects: usize,
    pub bytes: u64,
    /// Objects the push meant to send and found on the remote already, which is what a push
    /// run again after a failure skips.
    pub already: usize,
    pub moved: Option<(Option<Id>, Id)>,
    pub runs: usize,
    pub tags: usize,
    /// Runs and tags that another writer had already published under the same name.
    pub conflicts: Vec<String>,
    /// Chunks this repository had left on other remotes and the destination lacked, which were
    /// downloaded here first and are kept.
    pub brought: usize,
}

/// Sends a branch, with every run and tag the remote lacks. Objects go first and refs last, so
/// a reader never finds a ref whose objects are not there yet. The branch moves only if the
/// remote still holds what this repository last saw of it.
pub fn push(repo: &Repo, remote_name: Option<&str>, branch: Option<&str>) -> Result<Pushed> {
    let name = named(repo, remote_name)?;
    let location = url(repo, &name)?;
    let remote = open(&location, missing_hint(&location))?;
    let branch = match (branch, repo.head()?) {
        (Some(branch), _) => branch.to_owned(),
        (None, Head::Branch(branch)) => branch,
        (None, Head::Detached(_)) => bail!("HEAD is detached; name the branch to push"),
    };
    check_ref_name(&branch)?;
    let local = repo
        .read_ref(&format!("refs/heads/{branch}"))?
        .with_context(|| format!("no branch named {branch} (see `baros branch`)"))?;
    let heads = names(remote.list("refs/heads/")?, "refs/heads/");
    for theirs in heads.iter().filter(|h| check_ref_name(h).is_ok()) {
        if *theirs != branch && clashes(theirs, &branch) {
            bail!("{branch} clashes with the remote's branch {theirs}; push it under another name");
        }
    }

    let tracking = still_there(repo, remote.as_ref(), &name, &heads)?;
    let known_commits = reachable(repo, tracking.iter().copied())?;
    let mut known = HashSet::new();
    let mut known_absent = Vec::new();
    for tip in &tracking {
        let tree = [(repo.commit(tip)?.tree, Node::Tree)];
        collect(repo, &tree, &HashSet::new(), &mut known, &mut known_absent)?;
    }
    known.extend(known_absent);
    known.extend(known_commits.iter().copied());

    let remote_runs: HashSet<String> = names(remote.list("refs/runs/")?, "refs/runs/");
    let remote_tags: HashSet<String> = names(remote.list("refs/tags/")?, "refs/tags/");
    let runs: Vec<(String, Id)> = repo
        .refs("refs/runs")?
        .into_iter()
        .map(|(full, id)| (full.trim_start_matches("refs/runs/").to_owned(), id))
        .filter(|(run, _)| !remote_runs.contains(run))
        .collect();
    let tags: Vec<(String, Id)> = repo
        .refs("refs/tags")?
        .into_iter()
        .map(|(full, id)| (full.trim_start_matches("refs/tags/").to_owned(), id))
        .filter(|(tag, _)| !remote_tags.contains(tag))
        .collect();

    let mut roots = vec![(local, Node::Commit)];
    roots.extend(runs.iter().map(|(_, id)| (*id, Node::Run)));
    roots.extend(tags.iter().map(|(_, id)| (*id, Node::Commit)));
    let mut send = HashSet::new();
    let mut absent = Vec::new();
    collect(repo, &roots, &known, &mut send, &mut absent)?;
    absent.sort();
    absent.dedup();
    let there = pool::map(TRANSFERS, &absent, |id| remote.exists(&object_key(id)));
    let mut lacking = Vec::new();
    for (id, there) in absent.into_iter().zip(there) {
        if !there? {
            lacking.push(id);
        }
    }
    let brought = lacking.len();
    if !lacking.is_empty() {
        download_chunks(repo, lacking.clone())
            .with_context(|| format!("{name} lacks chunks this push needs"))?;
        send.extend(lacking);
    }
    let send: Vec<Id> = send.into_iter().collect();
    let (mut objects, mut bytes) = (0, 0);
    for sent in pool::map(TRANSFERS, &send, |id| upload(repo, remote.as_ref(), id)) {
        if let Some(size) = sent? {
            objects += 1;
            bytes += size;
        }
    }

    let key = format!("refs/heads/{branch}");
    let current = remote.get(&key)?.map(|b| parse_ref(&b, &key)).transpose()?;
    let moved = if current == Some(local) {
        None
    } else {
        if let Some(theirs) = current
            && (!repo.store.contains(&theirs) || !is_ancestor(repo, &theirs, &local)?)
        {
            let hint = match repo.head()? {
                Head::Branch(current) if current == branch => "run `baros pull` first".to_owned(),
                _ => format!("switch to {branch} and run `baros pull`"),
            };
            bail!("the remote's {branch} has commits this repository does not have; {hint}");
        }
        let old = current.map(|id| format!("{id}\n"));
        if !remote.swap(
            &key,
            old.as_deref().map(str::as_bytes),
            format!("{local}\n").as_bytes(),
        )? {
            bail!(
                "{branch} moved on the remote while this push ran; run `baros pull` and push again"
            );
        }
        Some((current, local))
    };
    {
        let _lock = repo.lock()?;
        repo.write_ref(&format!("refs/remotes/{name}/{branch}"), &local)?;
    }
    let mut conflicts = Vec::new();
    for (key, id) in runs
        .iter()
        .map(|(r, id)| (format!("refs/runs/{r}"), id))
        .chain(tags.iter().map(|(t, id)| (format!("refs/tags/{t}"), id)))
    {
        if !remote.swap(&key, None, format!("{id}\n").as_bytes())? {
            conflicts.push(key);
        }
    }
    let published: Vec<(String, Id)> = repo
        .refs("refs/tags")?
        .into_iter()
        .filter(|(tag, _)| remote_tags.contains(tag.trim_start_matches("refs/tags/")))
        .collect();
    let theirs = pool::map(TRANSFERS, &published, |(tag, _)| -> Result<Option<Id>> {
        remote.get(tag)?.map(|b| parse_ref(&b, tag)).transpose()
    });
    for ((tag, ours), theirs) in published.iter().zip(theirs) {
        if theirs? != Some(*ours) {
            conflicts.push(tag.clone());
        }
    }
    Ok(Pushed {
        objects,
        bytes,
        already: send.len() - objects,
        moved,
        runs: runs.len(),
        tags: tags.len(),
        conflicts,
        brought,
    })
}

/// The tips of this repository's remote-tracking branches that the remote still has: it still
/// lists the branch and still holds the commit. Only those say what a push can skip; a remote
/// that was emptied and prepared again has none of what it once had.
fn still_there(
    repo: &Repo,
    remote: &dyn Remote,
    name: &str,
    heads: &HashSet<String>,
) -> Result<Vec<Id>> {
    let prefix = format!("refs/remotes/{name}/");
    let listed: Vec<Id> = repo
        .refs(&format!("refs/remotes/{name}"))?
        .into_iter()
        .filter(|(full, _)| heads.contains(&full[prefix.len()..]))
        .map(|(_, id)| id)
        .collect();
    let held = pool::map(TRANSFERS, &listed, |id| remote.exists(&object_key(id)));
    let mut out = Vec::new();
    for (id, held) in listed.into_iter().zip(held) {
        if held? {
            out.push(id);
        }
    }
    Ok(out)
}

/// Adds to `out` every object reachable from `roots` that is not in `known`, without entering
/// known objects. Chunks this repository never downloaded go to `absent`: they came from a
/// remote, and a push has to make sure its destination has them.
fn collect(
    repo: &Repo,
    roots: &[(Id, Node)],
    known: &HashSet<Id>,
    out: &mut HashSet<Id>,
    absent: &mut Vec<Id>,
) -> Result<()> {
    let mut stack = roots.to_vec();
    while let Some((id, node)) = stack.pop() {
        if known.contains(&id) || out.contains(&id) {
            continue;
        }
        if node == Node::Chunk && !repo.store.contains(&id) {
            absent.push(id);
            continue;
        }
        out.insert(id);
        stack.extend(children(repo, &id, node)?);
    }
    Ok(())
}

/// Sends one object and returns its size, or `None` when the remote had it already.
fn upload(repo: &Repo, remote: &dyn Remote, id: &Id) -> Result<Option<u64>> {
    let bytes = repo.store.read(id)?;
    let sent = remote.put(&object_key(id), &bytes)?;
    Ok(sent.then_some(bytes.len() as u64))
}
