mod branches;
mod config;
mod experiments;
mod files;
mod gc;
mod history;
mod remotes;
mod worktrees;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};

use crate::cli::Command;
use crate::merge::Merged;
use crate::repo::Repo;
use crate::worktree::Local;

fn local(force: bool) -> Local {
    if force { Local::Discard } else { Local::Keep }
}

fn print_merged(merged: Merged) {
    match merged {
        Merged::UpToDate => eprintln!("already up to date"),
        Merged::FastForward(id) => eprintln!("fast-forward to {}", id.short()),
        Merged::Commit(id) => eprintln!("merged as {}", id.short()),
    }
}

pub fn dispatch(dir: Option<PathBuf>, command: Command) -> Result<ExitCode> {
    if let Some(dir) = &dir {
        std::env::set_current_dir(dir).with_context(|| format!("cannot use {}", dir.display()))?;
    }
    let cwd = std::env::current_dir().context("cannot read the current directory")?;
    let open = || -> Result<Repo> {
        let repo = Repo::discover(&cwd)?;
        repo.hold_objects()?;
        Ok(repo)
    };
    match command {
        Command::Init { path } => files::init(&path.map_or_else(|| cwd.clone(), |p| cwd.join(p)))?,
        Command::Add { paths } => files::add(&open()?, &cwd, &paths)?,
        Command::Status { short } => files::status(&open()?, short)?,
        Command::Commit { message } => files::commit(&open()?, &message)?,
        Command::Log {
            rev,
            max_count,
            oneline,
            paths,
        } => history::log(&open()?, &cwd, rev.as_deref(), max_count, oneline, &paths)?,
        Command::Show { target } => history::show(&open()?, target.as_deref())?,
        Command::Diff { from, to } => history::diff(&open()?, from.as_deref(), to.as_deref())?,
        Command::Branch {
            name,
            start,
            delete,
        } => branches::branch(&open()?, name.as_deref(), start.as_deref(), delete)?,
        Command::Switch {
            branch,
            create,
            force,
        } => branches::switch(&open()?, &branch, create, local(force))?,
        Command::Checkout { rev, force } => branches::checkout(&open()?, &rev, local(force))?,
        Command::Tag { name, rev, delete } => {
            branches::tag(&open()?, name.as_deref(), rev.as_deref(), delete)?
        }
        Command::Config { key, value } => config::config(&open()?, &key, value.as_deref())?,
        Command::Run {
            message,
            params,
            outputs,
            command,
        } => {
            return experiments::run(&open()?, &cwd, message, &params, &outputs, command);
        }
        Command::Metric { name, value, step } => crate::run::metric(&name, value, step)?,
        Command::Runs {
            rev,
            max_count,
            sort,
            delete,
        } => experiments::runs(
            &open()?,
            rev.as_deref(),
            max_count,
            sort.as_deref(),
            &delete,
        )?,
        Command::Compare { subjects } => experiments::compare(&open()?, &subjects)?,
        Command::Gc {
            keep_last,
            keep_best,
            remote,
            apply,
            take_over,
        } => gc::gc(
            &Repo::discover(&cwd)?,
            gc::Options {
                rule: crate::gc::Retention {
                    last: keep_last,
                    best: keep_best,
                },
                remote: remote.as_deref(),
                apply,
                take_over,
            },
        )?,
        Command::Merge { rev, prefer } => branches::merge(&open()?, &rev, prefer)?,
        Command::Worktree { action } => worktrees::worktree(&open()?, &cwd, action)?,
        Command::Remote { action } => remotes::remote(&open()?, &cwd, action)?,
        Command::Push {
            remote,
            branch,
            with_edits,
        } => remotes::push(&open()?, remote.as_deref(), branch.as_deref(), &with_edits)?,
        Command::Fetch { remote } => remotes::fetch(&open()?, remote.as_deref())?,
        Command::Pull {
            remote,
            branch,
            prefer,
        } => remotes::pull(&open()?, remote.as_deref(), branch.as_deref(), prefer)?,
        Command::Clone { url, path } => remotes::clone(&cwd, &url, path.as_deref())?,
    }
    Ok(ExitCode::SUCCESS)
}
