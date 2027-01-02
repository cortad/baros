use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};

use crate::compare::{self, all_runs, describe};
use crate::object::{Outcome, Run, check_metric_name, check_run_id};
use crate::output::{date, dim, duration, green, metrics, number, red};
use crate::remote;
use crate::repo::Repo;
use crate::run::{self, Plan};
use crate::series::{self, Point};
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

pub fn metric_series(repo: &Repo, id: &str, name: Option<&str>, csv: bool) -> Result<()> {
    if let Some(name) = name {
        check_metric_name(name)?;
    }
    let run = repo.run(id)?;
    let points = series::read(repo, &run)?;
    let shown: Vec<&Point> = points
        .iter()
        .filter(|p| name.is_none_or(|n| p.name == n))
        .collect();
    if let Some(name) = name
        && shown.is_empty()
    {
        bail!("run {id} did not report {name}; `baros show {id}` lists its metrics");
    }
    if csv {
        println!("step,metric,value");
        for p in shown {
            println!("{},{},{}", p.step, p.name, p.text);
        }
        return Ok(());
    }
    let step_width = shown
        .iter()
        .map(|p| p.step.to_string().len())
        .max()
        .unwrap_or(0);
    let name_width = shown.iter().map(|p| p.name.len()).max().unwrap_or(0);
    for p in shown {
        let step = format!("{:>step_width$}", p.step);
        match name {
            Some(_) => println!("{}  {}", dim(&step), number(p.value)),
            None => println!(
                "{}  {:name_width$}  {}",
                dim(&step),
                p.name,
                number(p.value)
            ),
        }
    }
    Ok(())
}

pub fn runs(
    repo: &Repo,
    rev: Option<&str>,
    max: usize,
    sort: Option<(&str, bool)>,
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
    let on = rev.map(|r| repo.resolve(r)).transpose()?;
    let all = all_runs(repo)?;
    let mut runs: Vec<&Run> = all
        .iter()
        .filter(|r| on.is_none() || r.version == on || r.output == on)
        .collect();
    let ranked = sort
        .map(|(spec, best)| rank(repo, &mut runs, spec, best))
        .transpose()?;
    for run in runs.into_iter().take(max) {
        let mut shown = run.metrics.clone();
        if let Some(ranked) = &ranked {
            if let Some(i) = shown.iter().position(|(n, _)| n == ranked.name) {
                shown[..=i].rotate_right(1);
            }
            if let Some(best) = ranked.best.as_ref().and_then(|b| b.get(&run.id)) {
                shown.insert(0, (format!("best {}", ranked.name), *best));
            }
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

struct Ranking<'a> {
    name: &'a str,
    /// Each run's best value, when the ranking is by best values.
    best: Option<HashMap<String, f64>>,
}

/// Orders runs by the metric `spec` names: smallest first, or largest first when it starts with
/// `-`. A run counts with its last value, or with `best` with its smallest or largest value over
/// the whole series. Runs that did not report it, or reported only NaN, follow in the order they
/// had.
fn rank<'a>(repo: &Repo, runs: &mut [&Run], spec: &'a str, best: bool) -> Result<Ranking<'a>> {
    let (name, largest_first) = match spec.strip_prefix('-') {
        Some(name) => (name, true),
        None => (spec, false),
    };
    check_metric_name(name)?;
    let mut values = HashMap::new();
    for run in runs.iter() {
        let value = if best {
            series::best(&series::read(repo, run)?, name, largest_first)
        } else {
            run.metric(name)
        };
        if let Some(value) = value.filter(|v| !v.is_nan()) {
            values.insert(run.id.clone(), value);
        }
    }
    if values.is_empty() {
        bail!("no run here reported {name}; `baros show <run>` lists the metrics of a run");
    }
    let value = |run: &Run| values.get(&run.id).copied();
    runs.sort_by(|a, b| match (value(a), value(b)) {
        (Some(x), Some(y)) if largest_first => y.total_cmp(&x),
        (Some(x), Some(y)) => x.total_cmp(&y),
        (x, y) => y.is_some().cmp(&x.is_some()),
    });
    Ok(Ranking {
        name,
        best: best.then_some(values),
    })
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
