use anyhow::Result;

use crate::compare::{all_runs, describe};
use crate::history::{chunks, first_parents, shared};
use crate::id::Id;
use crate::object::Commit;
use crate::output::{bold, clean, date, dim, duration, green, metrics, number, red, size, yellow};
use crate::repo::{Head, Repo};
use crate::snapshot::{Snapshot, flatten};
use crate::worktree::{self, Change, Lists};

/// Branch and tag names pointing at each commit, for decorating history.
fn labels(repo: &Repo) -> Result<Vec<(Id, String)>> {
    let head = repo.head()?;
    let mut out = Vec::new();
    for (name, id) in repo.refs("refs/heads")? {
        let branch = name.trim_start_matches("refs/heads/").to_owned();
        let label = match &head {
            Head::Branch(current) if *current == branch => format!("HEAD -> {branch}"),
            _ => branch,
        };
        out.push((id, label));
    }
    for (name, id) in repo.refs("refs/tags")? {
        out.push((
            id,
            format!("tag: {}", name.trim_start_matches("refs/tags/")),
        ));
    }
    if let Head::Detached(id) = head {
        out.push((id, "HEAD".to_owned()));
    }
    Ok(out)
}

fn decoration(labels: &[(Id, String)], id: &Id) -> String {
    let names: Vec<&str> = labels
        .iter()
        .filter(|(l, _)| l == id)
        .map(|(_, n)| n.as_str())
        .collect();
    if names.is_empty() {
        String::new()
    } else {
        format!(" ({})", names.join(", "))
    }
}

pub fn log(repo: &Repo, rev: Option<&str>, max: Option<usize>, oneline: bool) -> Result<()> {
    let start = repo.resolve(rev.unwrap_or("HEAD"))?;
    let labels = labels(repo)?;
    for (i, entry) in first_parents(repo, start)
        .take(max.unwrap_or(usize::MAX))
        .enumerate()
    {
        let (id, commit) = entry?;
        let decor = decoration(&labels, &id);
        if oneline {
            println!(
                "{}{decor} {}",
                yellow(&id.short()),
                commit.message.lines().next().unwrap_or("")
            );
            continue;
        }
        if i > 0 {
            println!();
        }
        print_commit(&id, &commit, &decor);
    }
    Ok(())
}

fn print_commit(id: &Id, commit: &Commit, decor: &str) {
    println!("{}", yellow(&format!("commit {id}{decor}")));
    let email = if commit.author.email.is_empty() {
        String::new()
    } else {
        format!(" <{}>", commit.author.email)
    };
    println!("Author: {}{email}", commit.author.name);
    println!("Date:   {}\n", date(commit.author.time));
    for line in commit.message.lines() {
        println!("    {line}");
    }
}

pub fn show(repo: &Repo, target: Option<&str>) -> Result<()> {
    let target = target.unwrap_or("HEAD");
    let runs = all_runs(repo)?;
    if let Some(run) = runs.iter().find(|r| r.id == target) {
        println!("{}", bold(&format!("run {}", run.id)));
        if let Some(version) = run.version {
            println!("Version: {}", version.short());
        }
        if let Some(output) = run.output {
            println!("Outputs: {}", output.short());
        }
        println!("Author:  {} on {}", run.author.name, run.host);
        println!(
            "Started: {}, took {}",
            date(run.started / 1000),
            duration(run.ended - run.started)
        );
        println!("Outcome: {}", describe(run.outcome));
        println!("Command: {}", clean(&run.command.join(" ")));
        if !run.message.is_empty() {
            println!();
            for line in run.message.lines() {
                println!("    {line}");
            }
        }
        for (key, value) in &run.params {
            println!("{} {key} = {value}", dim("param "));
        }
        for (name, value) in &run.metrics {
            println!("{} {name} {}", dim("metric"), number(*value));
        }
        return Ok(());
    }

    let id = repo.resolve(target)?;
    let commit = repo.commit(&id)?;
    print_commit(&id, &commit, &decoration(&labels(repo)?, &id));
    let before = match commit.parents.first() {
        Some(parent) => flatten(repo, &repo.commit(parent)?.tree)?,
        None => Snapshot::new(),
    };
    println!();
    print_changes(repo, &before, &flatten(repo, &commit.tree)?, &Lists::new())?;
    let on_it: Vec<_> = runs
        .iter()
        .filter(|r| r.version == Some(id) || r.output == Some(id))
        .collect();
    if !on_it.is_empty() {
        println!();
        for run in on_it {
            let shown = metrics(&run.metrics, 4);
            println!("run {}  {}  {}", run.id, describe(run.outcome), shown);
        }
    }
    Ok(())
}

/// Lists what changed between two versions, or from one to the working tree. The working tree
/// is hashed without storing anything, so looking costs no space.
pub fn diff(repo: &Repo, from: Option<&str>, to: Option<&str>) -> Result<()> {
    let before = match from {
        Some(rev) => flatten(repo, &repo.commit(&repo.resolve(rev)?)?.tree)?,
        None => match repo.head_commit()? {
            Some(head) => flatten(repo, &repo.commit(&head)?.tree)?,
            None => Snapshot::new(),
        },
    };
    let (after, lists) = match to {
        Some(rev) => (
            flatten(repo, &repo.commit(&repo.resolve(rev)?)?.tree)?,
            Lists::new(),
        ),
        None => worktree::current_unstored(repo)?,
    };
    print_changes(repo, &before, &after, &lists)
}

fn print_changes(repo: &Repo, before: &Snapshot, after: &Snapshot, lists: &Lists) -> Result<()> {
    let changes = worktree::changes(before, after);
    let width = changes
        .iter()
        .map(|(_, p)| p.chars().count())
        .max()
        .unwrap_or(0);
    for (change, path) in &changes {
        let detail = match change {
            Change::Added => size(after[path].content.size),
            Change::Deleted => size(before[path].content.size),
            Change::Modified => {
                let (old, new) = (&before[path].content, &after[path].content);
                let new_chunks = match lists.get(&new.id) {
                    Some(listed) => listed.clone(),
                    None => chunks(repo, new)?,
                };
                let shared = shared(&chunks(repo, old)?, &new_chunks);
                let new_bytes = new.size - shared.min(new.size);
                format!(
                    "{} -> {}, {} new",
                    size(old.size),
                    size(new.size),
                    size(new_bytes)
                )
            }
        };
        let mark = match change {
            Change::Added => green("A"),
            Change::Modified => yellow("M"),
            Change::Deleted => red("D"),
        };
        println!("{mark} {path:width$}  {}", dim(&detail));
    }
    Ok(())
}
