use std::collections::HashSet;

use anyhow::{Context, Result, bail};

use super::fill::download_chunks;
use super::graph::{Node, TRANSFERS, collect, names, object_key, parse_ref};
use super::sent::Sent;
use super::withheld::{
    Root, left_out, published_edits, refuse_reached, sent_edits, shared_runs, stayed_elsewhere,
};
use super::{Remote, deleted, lease, missing_hint, named, open, url};
use crate::history::{is_ancestor, reachable};
use crate::id::Id;
use crate::object::Run;
use crate::pool;
use crate::repo::{Head, Repo, check_ref_name, clashes};

pub struct Pushed {
    pub objects: usize,
    pub bytes: u64,
    pub moved: Option<(Option<Id>, Id)>,
    pub runs: usize,
    pub tags: usize,
    /// Runs and tags that another writer had already published under the same name.
    pub conflicts: Vec<String>,
    /// Chunks this repository had left on other remotes and the destination lacked, which were
    /// downloaded here first and are kept.
    pub brought: usize,
    /// Each run sent without the content of some of its uncommitted edits that this repository
    /// holds, with their paths.
    pub kept: Vec<(String, Vec<String>)>,
    /// A line for each run in this push whose edits stayed on another machine.
    pub elsewhere: Vec<String>,
    /// Each run named with `--with-edits`, with the paths of the edits this push sent.
    pub shared: Vec<(String, Vec<String>)>,
    /// The command that repeats this push: the remote it went to, and the branch when one was
    /// named, so a hint to add `--with-edits` sends the edits where this push went.
    pub again: String,
    /// Runs here that were deleted on the remote, which a push does not send back.
    pub withdrawn: Vec<String>,
    /// Objects this push sent again after a gc that started during it removed them.
    pub restored: usize,
}

/// Sends a branch, with every run and tag the remote lacks. Objects go first and refs last, so
/// a reader never finds a ref whose objects are not there yet. The branch moves only if the
/// remote still holds what this repository last saw of it, which is checked before anything is
/// sent; a push that fails after sending deletes what it created. The content of a run's
/// uncommitted edits is sent only for the runs `share` names, whether or not the remote has
/// them already.
pub fn push(
    repo: &Repo,
    remote_name: Option<&str>,
    branch: Option<&str>,
    share: &[String],
) -> Result<Pushed> {
    let shared = shared_runs(repo, share)?;
    let name = named(repo, remote_name)?;
    let location = url(repo, &name)?;
    let remote = open(&location, missing_hint(&location))?;
    let before = lease::before_push(remote.as_ref(), &name)?;
    let again = match branch {
        Some(branch) => format!("baros push {name} {branch}"),
        None => format!("baros push {name}"),
    };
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
    let key = format!("refs/heads/{branch}");
    let current = can_move(repo, remote.as_ref(), &branch, &key, local)?;

    let tracking = still_there(repo, remote.as_ref(), &name, &heads)?;
    let known_commits = reachable(repo, tracking.iter().copied())?;
    let mut known = HashSet::new();
    let mut known_absent = Vec::new();
    for tip in &tracking {
        let tree = [(repo.commit(tip)?.tree, Node::Tree)];
        collect(
            repo,
            &tree,
            &HashSet::new(),
            &HashSet::new(),
            &mut known,
            &mut known_absent,
        )?;
    }
    known.extend(known_absent);
    known.extend(known_commits.iter().copied());

    let remote_runs: HashSet<String> = names(remote.list("refs/runs/")?, "refs/runs/");
    let remote_tags: HashSet<String> = names(remote.list("refs/tags/")?, "refs/tags/");
    let gone = deleted::runs(remote.as_ref())?;
    let mut runs: Vec<(String, Id)> = repo
        .refs("refs/runs")?
        .into_iter()
        .map(|(full, id)| (full.trim_start_matches("refs/runs/").to_owned(), id))
        .filter(|(run, _)| !remote_runs.contains(run))
        .collect();
    let withdrawn: Vec<String> = runs
        .iter()
        .filter(|(run, _)| gone.contains(run))
        .map(|(run, _)| run.clone())
        .collect();
    runs.retain(|(run, _)| !gone.contains(run));
    let tags: Vec<(String, Id)> = repo
        .refs("refs/tags")?
        .into_iter()
        .map(|(full, id)| (full.trim_start_matches("refs/tags/").to_owned(), id))
        .filter(|(tag, _)| !remote_tags.contains(tag))
        .collect();

    let records: Vec<Run> = runs
        .iter()
        .map(|(run, _)| repo.run(run))
        .collect::<Result<_>>()?;
    let mut roots = vec![(Root::Branch(branch.clone()), local)];
    roots.extend(tags.iter().map(|(tag, id)| (Root::Tag(tag.clone()), *id)));
    for run in &records {
        if let Some(version) = run.version {
            roots.push((Root::Version(run.id.clone()), version));
        }
    }
    let unheld = refuse_reached(repo, remote.as_ref(), &roots, &known, &shared, &again)?;

    let commits: Vec<(Id, Node)> = roots.iter().map(|(_, id)| (*id, Node::Commit)).collect();
    let mut send = HashSet::new();
    let mut absent = Vec::new();
    collect(repo, &commits, &known, &unheld, &mut send, &mut absent)?;
    let kept = collect_runs(
        repo,
        &runs,
        &records,
        &known,
        &shared,
        &mut send,
        &mut absent,
    )?;
    let named: Vec<Run> = shared
        .iter()
        .filter(|run| remote_runs.contains(*run))
        .map(|run| repo.run(run))
        .collect::<Result<_>>()?;
    let elsewhere = stayed_elsewhere(repo, remote.as_ref(), records.iter().chain(&named))?;
    let earlier = published_edits(repo, remote.as_ref(), &named)?;
    collect(repo, &earlier, &known, &unheld, &mut send, &mut absent)?;
    let brought = bring_absent(repo, remote.as_ref(), &name, absent, &mut send)?;
    let shared = sent_edits(repo, &shared, &send)?;
    let send: Vec<Id> = send.into_iter().collect();
    let mut sent = Sent::upload(repo, remote.as_ref(), &name, &send)?;

    let moved = match move_branch(remote.as_ref(), &branch, &key, current, local) {
        Ok(moved) => moved,
        Err(error) => return Err(sent.undo(repo, remote.as_ref(), &name, &known, error)),
    };
    sent.wrote((local, Node::Commit));
    for root in &earlier {
        sent.wrote(*root);
    }
    if let Err(error) = track(repo, &name, &branch, local) {
        return Err(sent.undo(repo, remote.as_ref(), &name, &known, error));
    }
    let new_refs = runs
        .iter()
        .map(|(r, id)| (format!("refs/runs/{r}"), (*id, Node::Run)))
        .chain(
            tags.iter()
                .map(|(t, id)| (format!("refs/tags/{t}"), (*id, Node::Commit))),
        );
    let mut conflicts = Vec::new();
    for (key, root) in new_refs {
        match remote.swap(&key, None, format!("{}\n", root.0).as_bytes()) {
            Ok(true) => sent.wrote(root),
            Ok(false) => conflicts.push(key),
            Err(error) => return Err(sent.undo(repo, remote.as_ref(), &name, &known, error)),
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
    let restored = lease::after_push(remote.as_ref(), &name, before, || {
        put_back(repo, remote.as_ref(), &send)
    })?;
    Ok(Pushed {
        restored,
        withdrawn,
        objects: send.len(),
        bytes: sent.bytes,
        moved,
        runs: runs.len(),
        tags: tags.len(),
        conflicts,
        brought,
        kept,
        elsewhere,
        shared,
        again,
    })
}

/// Adds to `out` what `runs` bring, as [`collect`] does, leaving out their uncommitted edits
/// unless they are `shared`, and returns each run not shared with the paths of the edits this
/// repository holds and the remote still lacks.
fn collect_runs(
    repo: &Repo,
    runs: &[(String, Id)],
    records: &[Run],
    known: &HashSet<Id>,
    shared: &HashSet<String>,
    out: &mut HashSet<Id>,
    absent: &mut Vec<Id>,
) -> Result<Vec<(String, Vec<String>)>> {
    let mut left = Vec::new();
    for ((_, id), run) in runs.iter().zip(records) {
        let is_shared = shared.contains(&run.id);
        let files = left_out(repo, run, is_shared)?;
        let ids: HashSet<Id> = files.values().map(|leaf| leaf.content.id).collect();
        collect(repo, &[(*id, Node::Run)], known, &ids, out, absent)?;
        if !is_shared {
            left.push((run.id.clone(), files));
        }
    }
    Ok(left
        .into_iter()
        .filter_map(|(run, files)| {
            let paths: Vec<String> = files
                .into_iter()
                .filter(|(_, leaf)| repo.store.contains(&leaf.content.id))
                .filter(|(_, leaf)| !out.contains(&leaf.content.id))
                .filter(|(_, leaf)| !known.contains(&leaf.content.id))
                .map(|(path, _)| path)
                .collect();
            (!paths.is_empty()).then_some((run, paths))
        })
        .collect())
}

/// Sends again those of `sent` that the remote lacks, returning how many.
fn put_back(repo: &Repo, remote: &dyn Remote, sent: &[Id]) -> Result<usize> {
    let there = pool::map(TRANSFERS, sent, |id| remote.exists(&object_key(id)));
    let mut lacking = Vec::new();
    for (id, there) in sent.iter().zip(there) {
        if !there? {
            lacking.push(*id);
        }
    }
    let put = pool::map(TRANSFERS, &lacking, |id| -> Result<bool> {
        remote.put(&object_key(id), &repo.store.read(id)?)
    });
    for done in put {
        done?;
    }
    Ok(lacking.len())
}

/// Makes sure the remote has the chunks in `absent`, which this repository never downloaded:
/// those it lacks are downloaded from the other remotes and added to `send`. Returns how many.
fn bring_absent(
    repo: &Repo,
    remote: &dyn Remote,
    name: &str,
    mut absent: Vec<Id>,
    send: &mut HashSet<Id>,
) -> Result<usize> {
    absent.sort();
    absent.dedup();
    let there = pool::map(TRANSFERS, &absent, |id| remote.exists(&object_key(id)));
    let mut lacking = Vec::new();
    for (id, there) in absent.into_iter().zip(there) {
        if !there? {
            lacking.push(id);
        }
    }
    let nowhere = download_chunks(repo, lacking.clone())
        .with_context(|| format!("{name} lacks chunks this push needs"))?;
    if !nowhere.is_empty() {
        bail!(
            "{name} lacks chunks this push needs: {} are not stored here and no remote has them; add the remote that has them with `baros remote add`",
            nowhere.len()
        );
    }
    let brought = lacking.len();
    send.extend(lacking);
    Ok(brought)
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

/// The remote's tip of `branch`, once it is clear the push can move it to `local`: the tip is
/// `local` already, or this repository holds it and `local` descends from it.
fn can_move(
    repo: &Repo,
    remote: &dyn Remote,
    branch: &str,
    key: &str,
    local: Id,
) -> Result<Option<Id>> {
    let current = remote.get(key)?.map(|b| parse_ref(&b, key)).transpose()?;
    if let Some(theirs) = current
        && theirs != local
        && (!repo.store.contains(&theirs) || !is_ancestor(repo, &theirs, &local)?)
    {
        let hint = match repo.head()? {
            Head::Branch(current) if current == branch => "run `baros pull` first".to_owned(),
            _ => format!("switch to {branch} and run `baros pull`"),
        };
        bail!("the remote's {branch} has commits this repository does not have; {hint}");
    }
    Ok(current)
}

/// Moves the remote's `branch` from `current`, where [`can_move`] found it, to `local`.
fn move_branch(
    remote: &dyn Remote,
    branch: &str,
    key: &str,
    current: Option<Id>,
    local: Id,
) -> Result<Option<(Option<Id>, Id)>> {
    if current == Some(local) {
        return Ok(None);
    }
    let old = current.map(|id| format!("{id}\n"));
    let new = format!("{local}\n");
    if !remote.swap(key, old.as_deref().map(str::as_bytes), new.as_bytes())? {
        bail!("{branch} moved on the remote while this push ran; run `baros pull` and push again");
    }
    Ok(Some((current, local)))
}

fn track(repo: &Repo, name: &str, branch: &str, local: Id) -> Result<()> {
    let _lock = repo.lock()?;
    repo.write_ref(&format!("refs/remotes/{name}/{branch}"), &local)
}
