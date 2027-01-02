use std::time::Duration;

use anyhow::Result;

use crate::gc::{self, Retention};
use crate::object::Run;
use crate::output::{clean, count, date, dim, metrics, size};
use crate::remote;
use crate::repo::Repo;

/// How long gc waits for commands that are about to finish, such as a status or a commit.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct Options<'a> {
    pub rule: Retention,
    pub remote: Option<&'a str>,
    pub apply: bool,
    pub take_over: bool,
}

pub fn gc(repo: &Repo, options: Options) -> Result<()> {
    match options.remote {
        Some(name) => on_remote(repo, name, &options),
        None => here(repo, &options),
    }
}

fn here(repo: &Repo, options: &Options) -> Result<()> {
    let _alone = repo.own_objects(PATIENCE)?;
    let plan = gc::plan(repo, &options.rule)?;
    if options.apply {
        gc::apply(repo, &plan)?;
    }
    let deleted = tense(options.apply, "deleted", "would delete");
    print_runs(deleted, &plan.runs, &plan.kept);
    for (run, why) in &plan.spared {
        eprintln!("keeping run {}: {why}", run.id);
    }
    eprintln!(
        "{deleted} {} ({} of {})",
        count(plan.objects(), "object"),
        size(plan.freed()),
        size(plan.total)
    );
    if !plan.rewhole.is_empty() {
        eprintln!(
            "{} {} whole, since the versions they were deltas against go ({} added)",
            tense(options.apply, "stored", "would store"),
            count(plan.rewhole.len(), "chunk"),
            size(plan.added())
        );
    }
    say_dry_run(options.apply);
    Ok(())
}

fn on_remote(repo: &Repo, name: &str, options: &Options) -> Result<()> {
    repo.hold_objects()?;
    let collected = remote::collect(
        repo,
        Some(name),
        &options.rule,
        options.apply,
        options.take_over,
    )?;
    let deleted = tense(options.apply, "deleted", "would delete");
    let on = &collected.remote;
    print_runs(
        &format!("{deleted} on {on}"),
        &collected.runs,
        &collected.kept,
    );
    eprintln!(
        "{deleted} {} on {on} ({} of {})",
        count(collected.objects, "object"),
        size(collected.freed),
        size(collected.total)
    );
    say_dry_run(options.apply);
    Ok(())
}

fn tense<'a>(applied: bool, done: &'a str, would: &'a str) -> &'a str {
    if applied { done } else { would }
}

fn print_runs(deleted: &str, runs: &[Run], kept: &[(Run, Vec<String>)]) {
    for run in runs {
        let mut line = format!(
            "{deleted} run {}  {}",
            run.id,
            dim(&date(run.started / 1000))
        );
        if !run.metrics.is_empty() {
            line.push_str(&format!("  {}", metrics(&run.metrics, 3)));
        }
        if let Some(first) = run.message.lines().next().filter(|l| !l.is_empty()) {
            line.push_str(&format!("  {}", dim(&clean(first))));
        }
        eprintln!("{line}");
    }
    if runs.is_empty() {
        return;
    }
    for (run, why) in kept {
        eprintln!("keeping run {}: {}", run.id, why.join(", "));
    }
}

fn say_dry_run(applied: bool) {
    if !applied {
        eprintln!("nothing was deleted; run again with --apply to delete");
    }
}
