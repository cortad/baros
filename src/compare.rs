use std::collections::{BTreeSet, HashSet};

use anyhow::{Context, Result, bail};

use crate::edits::edits;
use crate::history::shared_bytes;
use crate::id::Id;
use crate::object::{Kind, Outcome, Run, check_metric_name};
use crate::output::{clean, delta, duration, number, size};
use crate::repo::Repo;
use crate::snapshot::{Leaf, Snapshot, flatten};

const FILE_ROWS: usize = 20;

/// Every run in the repository, newest first.
pub fn all_runs(repo: &Repo) -> Result<Vec<Run>> {
    let mut runs = repo
        .refs("refs/runs")?
        .into_iter()
        .map(|(name, _)| repo.run(name.trim_start_matches("refs/runs/")))
        .collect::<Result<Vec<_>>>()?;
    runs.sort_by(|a, b| b.started.cmp(&a.started).then_with(|| a.id.cmp(&b.id)));
    Ok(runs)
}

/// Orders runs by the metric `spec` names: smallest first, or largest first when it starts with
/// `-`. Runs that did not report it, or reported NaN, follow in the order they had.
pub fn rank<'a>(runs: &mut [&Run], spec: &'a str) -> Result<&'a str> {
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

pub fn describe(outcome: Outcome) -> String {
    match outcome {
        Outcome::Exited(code) => format!("exit {code}"),
        Outcome::Signaled(signal) => format!("signal {signal}"),
    }
}

/// One column of a comparison: a run, or a version with the latest run that produced or used it.
pub struct Subject {
    pub label: String,
    pub run: Option<Run>,
    pub files: Id,
    /// The run's uncommitted edits among `files` that are not stored here, which a push kept on
    /// the machine the run was made on.
    pub kept: HashSet<Id>,
}

pub fn subject(repo: &Repo, runs: &[Run], arg: &str) -> Result<Subject> {
    if let Some(run) = runs.iter().find(|r| r.id == arg) {
        let files = match run.output {
            Some(output) => repo.commit(&output)?.tree,
            None => run.snapshot,
        };
        return Ok(Subject {
            label: arg.to_owned(),
            run: Some(run.clone()),
            files,
            kept: kept(repo, Some(run))?,
        });
    }
    let commit = repo
        .resolve(arg)
        .with_context(|| format!("{arg} is neither a run nor a revision"))?;
    let run = runs
        .iter()
        .find(|r| r.output == Some(commit))
        .or_else(|| runs.iter().find(|r| r.version == Some(commit)))
        .cloned();
    let produced = run.as_ref().filter(|r| r.output == Some(commit));
    Ok(Subject {
        label: arg.to_owned(),
        kept: kept(repo, produced)?,
        run,
        files: repo.commit(&commit)?.tree,
    })
}

fn kept(repo: &Repo, run: Option<&Run>) -> Result<HashSet<Id>> {
    let Some(run) = run else {
        return Ok(HashSet::new());
    };
    Ok(edits(repo, run)?
        .into_values()
        .map(|leaf| leaf.content.id)
        .filter(|id| !repo.store.contains(id))
        .collect())
}

/// A side-by-side table: how each subject ran, its parameters, its metrics against the first,
/// and the files that differ from the first, with how much of each was already stored.
pub fn table(repo: &Repo, subjects: &[Subject]) -> Result<String> {
    let runs: Vec<Option<&Run>> = subjects.iter().map(|s| s.run.as_ref()).collect();
    let cell = |f: &dyn Fn(&Run) -> String| {
        runs.iter()
            .map(|r| r.map_or_else(|| "-".to_owned(), f))
            .collect()
    };
    let mut rows: Vec<(String, Vec<String>)> = vec![(
        String::new(),
        subjects.iter().map(|s| s.label.clone()).collect(),
    )];
    rows.push((
        "version".into(),
        cell(&|r| r.version.map_or_else(|| "-".into(), |v| v.short())),
    ));
    rows.push((
        "message".into(),
        cell(&|r| r.message.lines().next().unwrap_or("").to_owned()),
    ));
    rows.push(("author".into(), cell(&|r| r.author.name.clone())));
    rows.push(("host".into(), cell(&|r| r.host.clone())));
    rows.push(("took".into(), cell(&|r| duration(r.ended - r.started))));
    rows.push(("outcome".into(), cell(&|r| describe(r.outcome))));

    let keys: BTreeSet<&str> = runs
        .iter()
        .flatten()
        .flat_map(|r| r.params.iter().map(|(k, _)| k.as_str()))
        .collect();
    if !keys.is_empty() {
        rows.push(("params".into(), Vec::new()));
        for key in keys {
            rows.push((
                format!("  {key}"),
                cell(&|r| r.param(key).unwrap_or("-").to_owned()),
            ));
        }
    }

    let mut names: Vec<&str> = Vec::new();
    for (name, _) in runs.iter().flatten().flat_map(|r| &r.metrics) {
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    if !names.is_empty() {
        rows.push(("metrics".into(), Vec::new()));
        let first = runs[0];
        for name in names {
            let base = first.and_then(|r| r.metric(name));
            let values = runs
                .iter()
                .enumerate()
                .map(|(i, r)| match (r.and_then(|r| r.metric(name)), base) {
                    (None, _) => "-".to_owned(),
                    (Some(v), Some(b)) if i > 0 && v != b => {
                        format!("{}  {}", number(v), delta(b, v))
                    }
                    (Some(v), _) => number(v),
                })
                .collect();
            rows.push((format!("  {name}"), values));
        }
    }

    rows.extend(file_rows(repo, subjects)?);
    Ok(render(&rows))
}

fn file_rows(repo: &Repo, subjects: &[Subject]) -> Result<Vec<(String, Vec<String>)>> {
    let trees: Vec<Snapshot> = subjects
        .iter()
        .map(|s| flatten(repo, &s.files))
        .collect::<Result<_>>()?;
    let base = &trees[0];
    let paths: BTreeSet<&String> = trees[1..]
        .iter()
        .flat_map(|t| {
            t.iter()
                .filter(|(p, leaf)| base.get(*p) != Some(leaf))
                .map(|(p, _)| p)
                .chain(base.keys().filter(|p| !t.contains_key(*p)))
        })
        .collect();
    if paths.is_empty() {
        return Ok(vec![(
            "files".into(),
            vec!["same".to_owned(); subjects.len()],
        )]);
    }
    let mut rows = vec![("files".into(), Vec::new())];
    for path in paths.iter().take(FILE_ROWS) {
        let old = base.get(*path);
        let mut cells = vec![old.map_or_else(|| "-".to_owned(), |l| size(l.content.size))];
        for (tree, subject) in trees[1..].iter().zip(&subjects[1..]) {
            cells.push(match (old, tree.get(*path)) {
                (_, None) => "deleted".to_owned(),
                (None, Some(new)) => format!("added, {}", size(new.content.size)),
                (Some(old), Some(new)) if old == new => "same".to_owned(),
                (Some(old), Some(new)) => changed(repo, [(&subjects[0], old), (subject, new)])?,
            });
        }
        rows.push((format!("  {path}"), cells));
    }
    if paths.len() > FILE_ROWS {
        rows.push((
            format!("  and {} more", paths.len() - FILE_ROWS),
            Vec::new(),
        ));
    }
    Ok(rows)
}

/// How a file differs from the first subject to another: for a file of several chunks, how
/// much of it was stored already, unless either side is an edit a push kept on the machine its
/// run was made on. Nothing here reads file contents.
fn changed(repo: &Repo, sides: [(&Subject, &Leaf); 2]) -> Result<String> {
    let [(_, old), (_, new)] = sides;
    let bytes = size(new.content.size);
    if new.content.kind != Kind::List {
        return Ok(format!("{bytes}, changed"));
    }
    let kept = sides
        .iter()
        .find(|(subject, leaf)| subject.kept.contains(&leaf.content.id))
        .and_then(|(subject, _)| subject.run.as_ref());
    if let Some(run) = kept {
        return Ok(format!("{bytes}, edits kept on {}", clean(&run.host)));
    }
    let shared = shared_bytes(repo, &old.content, &new.content)?;
    Ok(format!(
        "{bytes}, {}% shared",
        shared * 100 / new.content.size.max(1)
    ))
}

fn render(rows: &[(String, Vec<String>)]) -> String {
    let label_width = rows
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(0);
    let columns = rows.iter().map(|(_, c)| c.len()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|i| {
            rows.iter()
                .filter_map(|(_, c)| c.get(i))
                .map(|c| c.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for (label, cells) in rows {
        let mut line = format!("{label:label_width$}");
        for (cell, width) in cells.iter().zip(&widths) {
            line.push_str(&format!("   {cell:width$}"));
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}
