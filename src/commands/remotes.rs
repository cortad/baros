use std::path::Path;

use anyhow::{Result, bail};

use crate::cli::RemoteAction;
use crate::merge::{Side, current_branch};
use crate::output::{clean, count, size};
use crate::remote::{self, Fetched};
use crate::repo::{Repo, check_ref_name};

use super::print_merged;

pub fn remote(repo: &Repo, cwd: &Path, action: Option<RemoteAction>) -> Result<()> {
    match action {
        None => {
            let config = repo.config()?;
            for name in config.names("remote", "url") {
                println!(
                    "{name}\t{}",
                    config
                        .get(&format!("remote.{name}.url"))
                        .unwrap_or_default()
                );
            }
        }
        Some(RemoteAction::Add { name, url }) => {
            check_ref_name(&name)?;
            if name.contains('/') {
                bail!("remote names cannot contain '/'");
            }
            if repo.config()?.get(&format!("remote.{name}.url")).is_some() {
                bail!("a remote named {name} already exists");
            }
            let (url, created) = remote::create(&url, cwd)?;
            let _lock = repo.lock()?;
            let mut config = repo.config()?;
            if config.get(&format!("remote.{name}.url")).is_some() {
                bail!("a remote named {name} already exists");
            }
            config.set(&format!("remote.{name}.url"), &url);
            config.save(repo)?;
            if created {
                eprintln!("prepared an empty remote at {url}");
            }
        }
        Some(RemoteAction::Remove { name }) => {
            let _lock = repo.lock()?;
            let mut config = repo.config()?;
            if config.get(&format!("remote.{name}.url")).is_none() {
                bail!("no remote named {name}");
            }
            config.remove_section(&format!("remote.{name}"));
            config.save(repo)?;
            for (tracking, _) in repo.refs(&format!("refs/remotes/{name}"))? {
                repo.delete_ref(&tracking)?;
            }
        }
    }
    Ok(())
}

pub fn push(repo: &Repo, name: Option<&str>, branch: Option<&str>, share: &[String]) -> Result<()> {
    let pushed = remote::push(repo, name, branch, share)?;
    if pushed.brought > 0 {
        eprintln!(
            "downloaded {} here from other remotes first, since this remote lacked them",
            count(pushed.brought, "chunk")
        );
    }
    match pushed.moved {
        Some((Some(old), new)) => eprintln!("{}..{}", old.short(), new.short()),
        Some((None, new)) => eprintln!("new branch at {}", new.short()),
        None => eprintln!("branch already up to date"),
    }
    eprintln!(
        "sent {} ({}), {}, {}",
        count(pushed.objects, "object"),
        size(pushed.bytes),
        count(pushed.runs, "run"),
        count(pushed.tags, "tag")
    );
    for (run, paths) in &pushed.shared {
        eprintln!(
            "sent run {run}'s uncommitted edits to {}",
            clean(&paths.join(", "))
        );
    }
    for (run, paths) in &pushed.kept {
        eprintln!(
            "kept run {run}'s uncommitted edits to {} on this machine; `{} --with-edits {run}` sends them",
            clean(&paths.join(", ")),
            pushed.again
        );
    }
    for line in &pushed.elsewhere {
        eprintln!("{line}");
    }
    for key in &pushed.conflicts {
        eprintln!("warning: the remote already has a different {key}; rename yours to publish it");
    }
    if pushed.restored > 0 {
        eprintln!(
            "sent {} again that a gc on the remote removed during this push",
            count(pushed.restored, "object")
        );
    }
    print_withdrawn("not sent", &pushed.withdrawn);
    Ok(())
}

/// Names the runs here that were deleted on the remote, with how to delete them here as well.
fn print_withdrawn(what: &str, runs: &[String]) {
    if runs.is_empty() {
        return;
    }
    let runs = clean(&runs.join(" "));
    eprintln!(
        "deleted on the remote, {what}: {runs}; `baros runs --delete {runs}` deletes them here too"
    );
}

pub fn fetch(repo: &Repo, name: Option<&str>) -> Result<()> {
    let fetched = remote::fetch(repo, name)?;
    for (branch, before, after) in &fetched.branches {
        match before {
            Some(before) => eprintln!("{branch}: {}..{}", before.short(), after.short()),
            None => eprintln!("{branch}: new at {}", after.short()),
        }
    }
    print_dropped(&fetched);
    eprintln!(
        "received {}, {}, {}",
        count(fetched.objects, "object"),
        count(fetched.runs, "new run"),
        count(fetched.tags, "new tag")
    );
    for (key, why) in &fetched.skipped {
        eprintln!("warning: skipped {key}: {why}");
    }
    print_withdrawn("still here", &fetched.withdrawn);
    Ok(())
}

/// Fetches, then merges. What the fetch dropped is printed first, so a merge that stops still
/// shows the commits those refs named.
pub fn pull(
    repo: &Repo,
    name: Option<&str>,
    theirs: Option<&str>,
    prefer: Option<Side>,
) -> Result<()> {
    if let Some(theirs) = theirs {
        check_ref_name(theirs)?;
    }
    let branch = current_branch(repo)?;
    let fetched = remote::fetch(repo, name)?;
    print_dropped(&fetched);
    let theirs = theirs.unwrap_or(&branch);
    let merged = remote::merge_fetched(repo, &fetched, &branch, theirs, prefer)?;
    print_merged(merged);
    Ok(())
}

fn print_dropped(fetched: &Fetched) {
    for (branch, was) in &fetched.dropped {
        eprintln!(
            "{branch}: gone from {}, no longer tracked here (was at {})",
            fetched.remote,
            was.short()
        );
    }
}

pub fn clone(cwd: &Path, url: &str, path: Option<&Path>) -> Result<()> {
    let dest = match path {
        Some(path) => cwd.join(path),
        None => {
            let name = url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|n| !n.is_empty() && !n.contains(':'));
            match name {
                Some(name) => cwd.join(name),
                None => bail!("name the directory to clone into"),
            }
        }
    };
    let (repo, skipped) = remote::clone(&remote::resolve(url, cwd)?, &dest)?;
    for (key, why) in &skipped {
        eprintln!("warning: skipped {key}: {why}");
    }
    eprintln!("cloned into {}", repo.root.display());
    Ok(())
}
