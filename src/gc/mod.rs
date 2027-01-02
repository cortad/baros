//! Deleting the runs a retention rule leaves out, then every object nothing reaches any more.
//!
//! What reaches an object here: a branch, tag, remote-tracking branch or run, the HEAD and the
//! index of every working tree, and, for a chunk kept as a delta, the file it was made against.
//! A delta whose base would go is stored whole first, so nothing that stays ever loses its base.

mod files;
mod retention;
pub mod walk;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;

use anyhow::{Context, Result, bail};

pub use retention::Retention;

use crate::compare::all_runs;
use crate::id::Id;
use crate::index::Index;
use crate::links::Node;
use crate::object::Run;
use crate::pool;
use crate::remote::delete_blocker;
use crate::repo::{Head, Repo};

/// What a gc deletes here, worked out before anything is.
pub struct Plan {
    /// Runs with outputs the rule keeps, with why.
    pub kept: Vec<(Run, Vec<String>)>,
    /// Runs the rule would delete that have to stay, with why.
    pub spared: Vec<(Run, String)>,
    pub runs: Vec<Run>,
    /// Objects and deltas that nothing left reaches.
    pub garbage: Vec<files::Held>,
    /// Files killed writers left behind.
    pub temporary: Vec<(std::path::PathBuf, u64)>,
    /// Chunks kept as deltas against a file that goes: each id, the bytes storing it whole
    /// adds, and the size of the delta that then goes.
    pub rewhole: Vec<(Id, u64, u64)>,
    /// Bytes the objects directory holds now.
    pub total: u64,
}

impl Plan {
    /// Distinct objects deleted.
    pub fn objects(&self) -> usize {
        self.garbage
            .iter()
            .map(|h| h.id)
            .collect::<HashSet<_>>()
            .len()
    }

    /// Bytes freed, before what storing chunks whole adds back.
    pub fn freed(&self) -> u64 {
        let garbage: u64 = self.garbage.iter().map(|h| h.size).sum();
        let temporary: u64 = self.temporary.iter().map(|(_, n)| n).sum();
        let deltas: u64 = self.rewhole.iter().map(|(_, _, delta)| delta).sum();
        garbage + temporary + deltas
    }

    pub fn added(&self) -> u64 {
        self.rewhole.iter().map(|(_, whole, _)| whole).sum()
    }
}

/// Works out what a gc with `rule` would delete. Callers hold [`Repo::own_objects`], so that
/// nothing changes between this and [`apply`].
pub fn plan(repo: &Repo, rule: &Retention) -> Result<Plan> {
    let runs = all_runs(repo)?;
    let (kept, mut doomed) = rule.split(&runs)?;
    let spared = spare(repo, &mut doomed)?;
    let gone: HashSet<&str> = doomed.iter().map(|r| r.id.as_str()).collect();
    let roots = roots(repo, &gone)?;
    let live = walk::reachable(roots, pool::cores(), |id| {
        if repo.store.contains(id) {
            repo.store.read(id).map(Some)
        } else {
            Ok(None)
        }
    })
    .context("cannot tell what is reachable, so nothing was deleted")?;

    let listing = files::list(repo.store.root())?;
    let total = listing.objects.iter().map(|h| h.size).sum::<u64>()
        + listing.temporary.iter().map(|(_, n)| n).sum::<u64>();
    let whole: HashMap<Id, u64> = listing
        .objects
        .iter()
        .filter(|h| !h.delta)
        .map(|h| (h.id, h.size))
        .collect();
    let mut rewhole = Vec::new();
    let mut garbage = Vec::new();
    for held in listing.objects {
        if !live.contains(&held.id) {
            garbage.push(held);
            continue;
        }
        if !held.delta {
            continue;
        }
        let Some(delta) = repo.store.delta_of(&held.id)? else {
            continue;
        };
        if !live.contains(&delta.base.id) {
            let len = delta.len as u64;
            let adds = if whole.get(&held.id) == Some(&len) {
                0
            } else {
                len
            };
            rewhole.push((held.id, adds, delta.size));
        }
    }
    Ok(Plan {
        kept: kept.into_iter().map(|k| (k.run.clone(), k.why)).collect(),
        spared,
        runs: doomed.into_iter().cloned().collect(),
        garbage,
        temporary: listing.temporary,
        rewhole,
        total,
    })
}

/// Deletes what `plan` names: runs first, then, once every chunk whose base goes is stored whole
/// and on the disk, the objects. Stopping at any point leaves every object that stays readable.
pub fn apply(repo: &Repo, plan: &Plan) -> Result<()> {
    if !plan.runs.is_empty() {
        let _lock = repo.lock()?;
        for run in &plan.runs {
            repo.delete_ref(&format!("refs/runs/{}", run.id))?;
        }
    }
    let stored = pool::map(pool::cores(), &plan.rewhole, |(id, _, _)| {
        repo.store.store_whole(id)
    });
    for done in stored {
        done?;
    }
    repo.store.persist()?;
    for (id, _, _) in &plan.rewhole {
        repo.store.remove_delta(id)?;
    }
    let paths = plan
        .garbage
        .iter()
        .map(|h| &h.path)
        .chain(plan.temporary.iter().map(|(path, _)| path));
    for path in paths {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("cannot delete {}", path.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Takes out of `doomed` each run whose deletion would let a push send its uncommitted edits,
/// until the rest can all go together, and returns those with why.
fn spare(repo: &Repo, doomed: &mut Vec<&Run>) -> Result<Vec<(Run, String)>> {
    let mut spared = Vec::new();
    loop {
        let ids: Vec<String> = doomed.iter().map(|r| r.id.clone()).collect();
        let mut blocked = None;
        for (i, run) in doomed.iter().enumerate() {
            if let Some(why) = delete_blocker(repo, run, &ids)? {
                blocked = Some((i, why));
                break;
            }
        }
        match blocked {
            Some((i, why)) => spared.push((doomed.remove(i).clone(), why)),
            None => return Ok(spared),
        }
    }
}

/// Every ref but the runs in `gone`, and the HEAD and index of every working tree.
fn roots(repo: &Repo, gone: &HashSet<&str>) -> Result<Vec<(Id, Node)>> {
    let mut roots = Vec::new();
    for (name, id) in repo.refs("refs")? {
        if let Some(run) = name.strip_prefix("refs/runs/") {
            if !gone.contains(run) {
                roots.push((id, Node::Run));
            }
        } else if ["refs/heads/", "refs/tags/", "refs/remotes/"]
            .iter()
            .any(|p| name.starts_with(p))
        {
            roots.push((id, Node::Commit));
        } else {
            bail!(
                "{name} is not a ref baros writes, so gc cannot tell what it keeps; nothing was deleted"
            );
        }
    }
    for tree in repo.worktrees()? {
        if let Head::Detached(id) = tree.head {
            roots.push((id, Node::Commit));
        }
        let index = Index::load_in(&tree.dir)
            .with_context(|| format!("cannot read the index of {}", tree.root.display()))?;
        for entry in index.entries.values() {
            roots.push((entry.leaf.content.id, Node::of(entry.leaf.content.kind)));
        }
    }
    Ok(roots)
}
