use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};

use crate::compare::{self, all_runs, describe};
use crate::id::Id;
use crate::object::{Outcome, Run, check_metric_name, check_run_id};
use crate::output::{date, dim, duration, green, metrics, red};
use crate::remote;
use crate::repo::{Repo, check_ref_name};
use crate::run::{self, Plan};
use crate::worktree;

pub fn run(
    repo: &Repo,
    cwd: &Path,
    message: String,
    params: &[String],
    outputs: &[String],
    command: Vec<String>,
) -> Result<ExitCode> {
    let params = params
        .iter()
        .map(|p| {
            let (key, value) = p
                .split_once('=')
                .with_context(|| format!("parameters are key=value (got {p:?})"))?;
            Ok((key.to_owned(), value.to_owned()))
        })
        .collect::<Result<_>>()?;
    let outputs = worktree::specs(repo, cwd, outputs)?;
    let run = run::run(
        repo,
        Plan {
            message,
            params,
            outputs,
            command,
        },
    )?;

    let outcome = match run.outcome {
        Outcome::Exited(0) => green("exit 0"),
        other => red(&describe(other)),
    };
    let mut line = format!(
        "run {} {outcome} after {}",
        run.id,
        duration(run.ended - run.started)
    );
    if !run.metrics.is_empty() {
        line.push_str(&format!("  {}", metrics(&run.metrics, 6)));
    }
    eprintln!("{line}");
    if let Some(output) = run.output {
        eprintln!(
            "outputs kept in {} (baros checkout {})",
            output.short(),
            run.id
        );
    }
    Ok(match run.outcome {
        Outcome::Exited(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Outcome::Signaled(signal) => ExitCode::from(u8::try_from(128 + signal).unwrap_or(1)),
    })
}

pub fn runs(
    repo: &Repo,
    rev: Option<&str>,
    max: usize,
    sort: Option<&str>,
    delete: &[String],
) -> Result<()> {
    if !delete.is_empty() {
        let _lock = repo.lock()?;
        for id in delete {
            check_run_id(id)?;
            if repo.read_ref(&format!("refs/runs/{id}"))?.is_none() {
                bail!("no run named {id} (see `baros runs`); nothing was deleted");
            }
        }
        for id in delete {
            remote::refuse_delete(repo, &repo.run(id)?, delete)?;
        }
        for id in delete {
            repo.delete_ref(&format!("refs/runs/{id}"))?;
            eprintln!("deleted run {id}");
        }
        return Ok(());
    }
    let on = rev.map(|r| On::of(repo, r)).transpose()?;
    let all = all_runs(repo)?;
    let mut runs: Vec<&Run> = all
        .iter()
        .filter(|r| on.as_ref().is_none_or(|on| on.holds(r)))
        .collect();
    let ranked = sort.map(|spec| rank(&mut runs, spec)).transpose()?;
    for run in runs.into_iter().take(max) {
        let mut shown = run.metrics.clone();
        if let Some(i) = ranked.and_then(|name| shown.iter().position(|(n, _)| n == name)) {
            shown[..=i].rotate_right(1);
        }
        let summary = metrics(&shown, 3);
        let outcome = if run.outcome.succeeded() {
            green(&describe(run.outcome))
        } else {
            red(&describe(run.outcome))
        };
        let version = run.version.map_or_else(|| "-".to_owned(), |v| v.short());
        println!(
            "{}  {}  {:<10}  {}  {:>8}  {}  {}",
            run.id,
            dim(&date(run.started / 1000)),
            version,
            outcome,
            duration(run.ended - run.started),
            summary,
            dim(run.message.lines().next().unwrap_or(""))
        );
    }
    Ok(())
}

/// What `baros runs <rev>` lists: the runs started on a branch, when `rev` names one, or the
/// runs that started from or produced a version.
enum On {
    Branch(String, Id),
    Version(Id),
}

impl On {
    fn of(repo: &Repo, rev: &str) -> Result<On> {
        let commit = repo.resolve(rev)?;
        let branch =
            check_ref_name(rev).is_ok() && repo.read_ref(&format!("refs/heads/{rev}"))?.is_some();
        Ok(if branch {
            On::Branch(rev.to_owned(), commit)
        } else {
            On::Version(commit)
        })
    }

    /// A run from before runs kept their branch counts for a branch the old way, by the commit
    /// the branch points at.
    fn holds(&self, run: &Run) -> bool {
        let at = |commit: &Id| run.version == Some(*commit) || run.output == Some(*commit);
        match (self, &run.branch) {
            (On::Branch(name, _), Some(branch)) => branch == name,
            (On::Branch(_, commit), None) | (On::Version(commit), _) => at(commit),
        }
    }
}

/// Orders runs by the metric `spec` names: smallest first, or largest first when it starts with
/// `-`. Runs that did not report it, or reported NaN, follow in the order they had.
fn rank<'a>(runs: &mut [&Run], spec: &'a str) -> Result<&'a str> {
    let (name, largest_first) = match spec.strip_prefix('-') {
        Some(name) => (name, true),
        None => (spec, false),
    };
    check_metric_name(name)?;
    let value = |run: &Run| run.metric(name).filter(|v| !v.is_nan());
    if !runs.iter().any(|r| value(r).is_some()) {
        bail!("no run here reported {name}; `baros show <run>` lists the metrics of a run");
    }
    runs.sort_by(|a, b| match (value(a), value(b)) {
        (Some(x), Some(y)) if largest_first => y.total_cmp(&x),
        (Some(x), Some(y)) => x.total_cmp(&y),
        (x, y) => y.is_some().cmp(&x.is_some()),
    });
    Ok(name)
}

pub fn compare(repo: &Repo, args: &[String]) -> Result<()> {
    let runs = all_runs(repo)?;
    let subjects = args
        .iter()
        .map(|a| compare::subject(repo, &runs, a))
        .collect::<Result<Vec<_>>>()?;
    print!("{}", compare::table(repo, &subjects)?);
    Ok(())
}
