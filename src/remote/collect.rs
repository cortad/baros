//! gc on a remote: deleting the runs a retention rule leaves out, then every object that no
//! branch, tag or run left on the remote reaches. Remotes keep every object whole, so there
//! are no delta bases to keep.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};

use super::graph::{TRANSFERS, object_key, parse_ref};
use super::{Remote, deleted, lease, missing_hint, named, open, url};
use crate::gc::{Retention, walk};
use crate::id::Id;
use crate::links::Node;
use crate::object::Run;
use crate::pool;
use crate::repo::Repo;

/// What a gc deletes on a remote.
pub struct Collected {
    pub remote: String,
    pub kept: Vec<(Run, Vec<String>)>,
    pub runs: Vec<Run>,
    /// The number of objects nothing reaches, and the bytes they hold.
    pub objects: usize,
    pub freed: u64,
    /// Bytes the remote's objects hold now.
    pub total: u64,
}

struct Plan {
    collected: Collected,
    records: Vec<(String, Id)>,
    /// Runs already marked deleted whose refs a stopped gc left behind.
    stale: Vec<String>,
    garbage: Vec<String>,
}

/// Works out what a gc with `rule` deletes on the remote `name`, and deletes it when `apply`
/// is set. Deleting happens under the remote's gc lease, taken before anything is read, so a
/// push that ran meanwhile puts back what it needs; `take_over` takes a lease a stopped gc left.
pub fn collect(
    repo: &Repo,
    name: Option<&str>,
    rule: &Retention,
    apply: bool,
    take_over: bool,
) -> Result<Collected> {
    let name = named(repo, name)?;
    let location = url(repo, &name)?;
    let remote = open(&location, missing_hint(&location))?;
    let remote = remote.as_ref();
    if !apply {
        return Ok(plan(repo, remote, &name, rule)?.collected);
    }
    let held = lease::take(remote, &name, take_over)?;
    let done = plan(repo, remote, &name, rule).and_then(|plan| {
        sweep(remote, &plan)?;
        Ok(plan.collected)
    });
    match (done, held.release()) {
        (Ok(collected), Ok(())) => Ok(collected),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(lease)) => Err(error.context(format!(
            "{lease:#}; the gc lease on {name} is still held, and pushes to it stop until `baros gc --remote {name} --apply --take-over` runs"
        ))),
    }
}

fn plan(repo: &Repo, remote: &dyn Remote, name: &str, rule: &Retention) -> Result<Plan> {
    let gone = deleted::runs(remote)?;
    let mut commits = Vec::new();
    let mut run_keys = Vec::new();
    let mut stale = Vec::new();
    for key in remote.list("refs/")? {
        if let Some(run) = key.strip_prefix("refs/runs/") {
            if gone.contains(run) {
                stale.push(run.to_owned());
            } else {
                run_keys.push(key);
            }
        } else if key.starts_with("refs/heads/") || key.starts_with("refs/tags/") {
            commits.push(key);
        } else {
            bail!(
                "{name}'s {key} is not a ref baros writes, so gc cannot tell what it keeps; nothing was deleted"
            );
        }
    }
    let read = |id: &Id| read_object(repo, remote, id);
    let tips = |keys: &[String]| -> Result<Vec<(String, Id)>> {
        let found = pool::map(TRANSFERS, keys, |key| -> Result<Option<Id>> {
            remote.get(key)?.map(|b| parse_ref(&b, key)).transpose()
        });
        let mut out = Vec::new();
        for (key, id) in keys.iter().zip(found) {
            if let Some(id) = id? {
                out.push((key.clone(), id));
            }
        }
        Ok(out)
    };
    let commits = tips(&commits)?;
    let records = tips(&run_keys)?;
    let decoded = pool::map(TRANSFERS, &records, |(key, id)| -> Result<Run> {
        let bytes = read(id)?.with_context(|| format!("{name} lacks the record {key} names"))?;
        let run = Run::decode(&bytes).with_context(|| format!("{name}'s {key} is corrupt"))?;
        if *key != format!("refs/runs/{}", run.id) {
            bail!("{name}'s {key} names the record of run {}", run.id);
        }
        Ok(run)
    });
    let mut runs = decoded.into_iter().collect::<Result<Vec<_>>>()?;
    runs.sort_by(|a, b| b.started.cmp(&a.started).then_with(|| a.id.cmp(&b.id)));
    let record: HashMap<&str, Id> = records
        .iter()
        .map(|(key, id)| (&key["refs/runs/".len()..], *id))
        .collect();

    let (kept, doomed) = rule.split(&runs)?;
    let doomed_records: Vec<(String, Id)> = doomed
        .iter()
        .map(|run| (run.id.clone(), record[run.id.as_str()]))
        .collect();
    let mut roots: Vec<(Id, Node)> = commits.iter().map(|(_, id)| (*id, Node::Commit)).collect();
    roots.extend(
        records
            .iter()
            .filter(|(_, id)| !doomed_records.iter().any(|(_, gone)| gone == id))
            .map(|(_, id)| (*id, Node::Run)),
    );
    let live = walk::reachable(roots, TRANSFERS, read).with_context(|| {
        format!("cannot tell what is reachable on {name}, so nothing was deleted")
    })?;

    let mut total = 0;
    let mut freed = 0;
    let mut garbage = Vec::new();
    for (key, size) in remote.list_sized("objects/")? {
        let Some(id) = object_id(&key) else { continue };
        total += size;
        if !live.contains(&id) {
            freed += size;
            garbage.push(key);
        }
    }
    Ok(Plan {
        collected: Collected {
            remote: name.to_owned(),
            kept: kept.into_iter().map(|k| (k.run.clone(), k.why)).collect(),
            runs: doomed.into_iter().cloned().collect(),
            objects: garbage.len(),
            freed,
            total,
        },
        records: doomed_records,
        stale,
        garbage,
    })
}

fn sweep(remote: &dyn Remote, plan: &Plan) -> Result<()> {
    for (run, record) in &plan.records {
        deleted::mark(remote, run, record)?;
        remote.delete(&format!("refs/runs/{run}"))?;
    }
    for run in &plan.stale {
        remote.delete(&format!("refs/runs/{run}"))?;
    }
    let results = pool::map(TRANSFERS, &plan.garbage, |key| remote.delete(key));
    results.into_iter().collect()
}

/// An object as this repository holds it, or as the remote does, checked against its id.
fn read_object(repo: &Repo, remote: &dyn Remote, id: &Id) -> Result<Option<Vec<u8>>> {
    if repo.store.contains(id) {
        return repo.store.read(id).map(Some);
    }
    match remote.get(&object_key(id))? {
        Some(bytes) if Id::of(&bytes) == *id => Ok(Some(bytes)),
        Some(_) => bail!("the remote's copy of object {id} is corrupt"),
        None => Ok(None),
    }
}

/// The object a key under `objects/` holds, when it is named the way a push names objects.
fn object_id(key: &str) -> Option<Id> {
    let (high, low) = key.strip_prefix("objects/")?.split_once('/')?;
    Id::parse(&format!("{high}{low}")).filter(|id| object_key(id) == key)
}
