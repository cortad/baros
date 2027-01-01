use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};

use crate::compare::{self, all_runs, describe};
use crate::object::Outcome;
use crate::object::check_run_id;
use crate::output::{date, dim, duration, green, metrics, red};
use crate::repo::Repo;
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

pub fn runs(repo: &Repo, rev: Option<&str>, max: usize, delete: &[String]) -> Result<()> {
    if !delete.is_empty() {
        let _lock = repo.lock()?;
        for id in delete {
            check_run_id(id)?;
            if repo.read_ref(&format!("refs/runs/{id}"))?.is_none() {
                bail!("no run named {id} (see `baros runs`); nothing was deleted");
            }
        }
        for id in delete {
            repo.delete_ref(&format!("refs/runs/{id}"))?;
            eprintln!("deleted run {id}");
        }
        return Ok(());
    }
    let on = rev.map(|r| repo.resolve(r)).transpose()?;
    let runs = all_runs(repo)?;
    let shown = runs
        .iter()
        .filter(|r| on.is_none() || r.version == on || r.output == on)
        .take(max);
    for run in shown {
        let summary = metrics(&run.metrics, 3);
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

pub fn compare(repo: &Repo, args: &[String]) -> Result<()> {
    let runs = all_runs(repo)?;
    let subjects = args
        .iter()
        .map(|a| compare::subject(repo, &runs, a))
        .collect::<Result<Vec<_>>>()?;
    print!("{}", compare::table(repo, &subjects)?);
    Ok(())
}
