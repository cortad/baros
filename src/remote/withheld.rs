//! What a push sends of runs' uncommitted edits: their tree entries always, and their content
//! only for the runs named with `--with-edits`. A ref at a run's outputs would send that content
//! too, so a push through one stops, and so does deleting the run while one, or a detached HEAD,
//! is there.

use std::collections::HashSet;

use anyhow::{Result, bail};

use super::Remote;
use super::graph::{Node, TRANSFERS, object_key};
use crate::compare::all_runs;
use crate::edits::{edits, stayed};
use crate::history::{is_ancestor, reachable};
use crate::id::Id;
use crate::object::{Run, check_run_id};
use crate::output::clean;
use crate::pool;
use crate::repo::{Head, Repo};
use crate::snapshot::Snapshot;

/// The runs `names` gives, each checked to be a run here.
pub(super) fn shared_runs(repo: &Repo, names: &[String]) -> Result<HashSet<String>> {
    for name in names {
        check_run_id(name)?;
        if repo.read_ref(&format!("refs/runs/{name}"))?.is_none() {
            bail!("no run named {name} here (see `baros runs`)");
        }
    }
    Ok(names.iter().cloned().collect())
}

/// A commit a push walks from, or that `runs --delete` counts, as a refusal names it.
pub enum Root {
    Branch(String),
    Tag(String),
    Version(String),
    /// A working tree's detached HEAD, by the tree's root.
    Head(String),
}

impl Root {
    fn name(&self) -> String {
        match self {
            Root::Branch(branch) => format!("branch {branch}"),
            Root::Tag(tag) => format!("tag {tag}"),
            Root::Version(run) => format!("run {run}'s version"),
            Root::Head(root) => format!("HEAD in {root}"),
        }
    }

    /// How to take this root away.
    fn release(&self) -> String {
        match self {
            Root::Branch(branch) => {
                format!("delete branch {branch} with `baros branch -d {branch}`")
            }
            Root::Tag(tag) => format!("delete tag {tag} with `baros tag -d {tag}`"),
            Root::Version(run) => format!("delete run {run} with `baros runs --delete {run}`"),
            Root::Head(root) => format!("check out a branch in {root}"),
        }
    }

    /// How to push without sending what this root reaches.
    fn instead(&self) -> String {
        match self {
            Root::Branch(_) => "push another branch".to_owned(),
            _ => self.release(),
        }
    }
}

/// Refuses a push when one of `roots` reaches the outputs of a run that is not `shared` and
/// whose edits, as this repository holds them, the remote lacks. An outputs commit holds every
/// file its run ran on, so sending it would send the edits a push otherwise keeps. Outputs
/// `known` to the remote are no concern. `again` is the command that repeats this push; the hint
/// adds every run named already and every run refused, so following it once is enough. Returns
/// the edits in the outputs reached that this repository does not hold, which no push from here
/// can send.
pub(super) fn refuse_reached(
    repo: &Repo,
    remote: &dyn Remote,
    roots: &[(Root, Id)],
    known: &HashSet<Id>,
    shared: &HashSet<String>,
    again: &str,
) -> Result<HashSet<Id>> {
    let reached = reachable(repo, roots.iter().map(|(_, id)| *id))?;
    let runs = all_runs(repo)?;
    let mut unheld = HashSet::new();
    let mut refused = Vec::new();
    let mut named: Vec<&str> = shared.iter().map(String::as_str).collect();
    let mut instead = Vec::new();
    for run in &runs {
        let Some(output) = run.output else { continue };
        if known.contains(&output) || !reached.contains(&output) {
            continue;
        }
        let (held, elsewhere) = held_here(repo, edits(repo, run)?);
        unheld.extend(elsewhere.values().map(|leaf| leaf.content.id));
        if shared.contains(&run.id) {
            continue;
        }
        let missing = lacking(remote, held)?;
        if !missing.is_empty() {
            let root = reaching(repo, roots, &output)?;
            refused.push(format!(
                "{} reaches the outputs of run {}, which hold its uncommitted edits to {}",
                root.name(),
                run.id,
                paths(&missing)
            ));
            named.push(&run.id);
            let way = root.instead();
            if !instead.contains(&way) {
                instead.push(way);
            }
        }
    }
    if refused.is_empty() {
        return Ok(unheld);
    }
    named.sort_unstable();
    let flags: Vec<String> = named
        .iter()
        .map(|run| format!("--with-edits {run}"))
        .collect();
    bail!(
        "{}; a push keeps those on this machine, so check them and send them with `{again} {}`, or {}",
        refused.join("; "),
        flags.join(" "),
        instead.join(" and ")
    )
}

fn reaching<'a>(repo: &Repo, roots: &'a [(Root, Id)], commit: &Id) -> Result<&'a Root> {
    for (root, id) in roots {
        if is_ancestor(repo, commit, id)? {
            return Ok(root);
        }
    }
    Ok(&roots[0].0)
}

/// Refuses to delete `run` while it has uncommitted edits and a branch, a tag, the version of a
/// run not in `deleting` or a detached HEAD reaches its outputs. A push finds those edits
/// through the run, so once the run is gone, a push of that ref, or of one made at that HEAD,
/// to any remote sends them. Whether some remote already has them does not matter:
/// `--with-edits` consents for one remote, and the edits of a run fetched without them can
/// still be brought from the remote that has them.
pub fn refuse_delete(repo: &Repo, run: &Run, deleting: &[String]) -> Result<()> {
    match delete_blocker(repo, run, deleting)? {
        Some(why) => bail!("{why}. Nothing was deleted"),
        None => Ok(()),
    }
}

/// Why [`refuse_delete`] refuses, or `None` when `run` can go.
pub fn delete_blocker(repo: &Repo, run: &Run, deleting: &[String]) -> Result<Option<String>> {
    let Some(output) = run.output else {
        return Ok(None);
    };
    let files = edits(repo, run)?;
    if files.is_empty() {
        return Ok(None);
    }
    let mut reaching = Vec::new();
    for (root, id) in local_roots(repo, deleting)? {
        if is_ancestor(repo, &output, &id)? {
            reaching.push(root);
        }
    }
    let names: Vec<String> = reaching.iter().map(Root::name).collect();
    let (verb, them, while_here) = match &names[..] {
        [] => return Ok(None),
        [one] => ("reaches", one.clone(), format!("{one} is")),
        _ => ("reach", "them".to_owned(), "they are".to_owned()),
    };
    let releases: Vec<String> = reaching.iter().map(Root::release).collect();
    Ok(Some(format!(
        "{} {verb} the outputs of run {}, which hold its uncommitted edits to {}. The run is what keeps a push from sending those edits through {them}, so it stays while {while_here} here. First {}",
        names.join(", "),
        run.id,
        paths(&files),
        releases.join(" and ")
    )))
}

/// Every branch and tag here, the versions of the runs not in `skip`, and the HEAD of every
/// working tree detached at a commit, from which a branch or tag can be made at any time.
fn local_roots(repo: &Repo, skip: &[String]) -> Result<Vec<(Root, Id)>> {
    let mut roots = Vec::new();
    for (full, id) in repo.refs("refs/heads")? {
        let branch = full.trim_start_matches("refs/heads/").to_owned();
        roots.push((Root::Branch(branch), id));
    }
    for (full, id) in repo.refs("refs/tags")? {
        let tag = full.trim_start_matches("refs/tags/").to_owned();
        roots.push((Root::Tag(tag), id));
    }
    for run in all_runs(repo)? {
        if skip.contains(&run.id) {
            continue;
        }
        if let Some(version) = run.version {
            roots.push((Root::Version(run.id), version));
        }
    }
    for tree in repo.worktrees()? {
        if let Head::Detached(id) = tree.head {
            roots.push((Root::Head(clean(&tree.root.display().to_string())), id));
        }
    }
    Ok(roots)
}

/// `files` split into those whose content is stored here and those whose content is not.
fn held_here(repo: &Repo, files: Snapshot) -> (Snapshot, Snapshot) {
    files
        .into_iter()
        .partition(|(_, leaf)| repo.store.contains(&leaf.content.id))
}

fn paths(files: &Snapshot) -> String {
    let paths: Vec<&str> = files.keys().map(String::as_str).collect();
    clean(&paths.join(", "))
}

/// What a push leaves out of `run`: its uncommitted edits, or when the run is shared, those of
/// them not stored here, as a run fetched without its edits has none.
pub(super) fn left_out(repo: &Repo, run: &Run, shared: bool) -> Result<Snapshot> {
    let mut files = edits(repo, run)?;
    if shared {
        files.retain(|_, leaf| !repo.store.contains(&leaf.content.id));
    }
    Ok(files)
}

/// The uncommitted edits of `runs`, named runs the remote already has, which an earlier push
/// left out, as far as this repository holds them and the remote still lacks them.
pub(super) fn published_edits(
    repo: &Repo,
    remote: &dyn Remote,
    runs: &[Run],
) -> Result<Vec<(Id, Node)>> {
    let mut files = Snapshot::new();
    for run in runs {
        let (held, _) = held_here(repo, edits(repo, run)?);
        for (path, leaf) in held {
            files.insert(format!("{}/{path}", run.id), leaf);
        }
    }
    Ok(lacking(remote, files)?
        .into_values()
        .map(|leaf| (leaf.content.id, Node::of(leaf.content.kind)))
        .collect())
}

/// For each of `runs` whose uncommitted edits this repository does not hold and the remote
/// lacks, a line saying where they stayed, since no push from here can send them.
pub(super) fn stayed_elsewhere<'a>(
    repo: &Repo,
    remote: &dyn Remote,
    runs: impl IntoIterator<Item = &'a Run>,
) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for run in runs {
        let (_, unheld) = held_here(repo, edits(repo, run)?);
        let missing = lacking(remote, unheld)?;
        if !missing.is_empty() {
            let paths: Vec<String> = missing.into_keys().collect();
            lines.push(stayed(run, &paths));
        }
    }
    Ok(lines)
}

/// Each `shared` run with the paths of its uncommitted edits among the objects in `sent`.
pub(super) fn sent_edits(
    repo: &Repo,
    shared: &HashSet<String>,
    sent: &HashSet<Id>,
) -> Result<Vec<(String, Vec<String>)>> {
    let mut runs: Vec<&String> = shared.iter().collect();
    runs.sort();
    let mut out = Vec::new();
    for run in runs {
        let paths: Vec<String> = edits(repo, &repo.run(run)?)?
            .into_iter()
            .filter(|(_, leaf)| sent.contains(&leaf.content.id))
            .map(|(path, _)| path)
            .collect();
        if !paths.is_empty() {
            out.push((run.clone(), paths));
        }
    }
    Ok(out)
}

/// The files of `files` whose content the remote lacks.
fn lacking(remote: &dyn Remote, files: Snapshot) -> Result<Snapshot> {
    let leaves: Vec<_> = files.into_iter().collect();
    let there = pool::map(TRANSFERS, &leaves, |(_, leaf)| {
        remote.exists(&object_key(&leaf.content.id))
    });
    let mut out = Snapshot::new();
    for ((path, leaf), there) in leaves.into_iter().zip(there) {
        if !there? {
            out.insert(path, leaf);
        }
    }
    Ok(out)
}
