use anyhow::{Context, Result, bail};

use crate::compare::all_runs;
use crate::history::reachable;
use crate::id::Id;
use crate::merge::{Side, current_branch, merge_into_head};
use crate::object::{Run, check_run_id};
use crate::output::green;
use crate::remote;
use crate::repo::{Head, Repo, check_ref_name, clashes};
use crate::snapshot::{Snapshot, flatten};
use crate::worktree::{self, Local};

use super::print_merged;

pub fn branch(repo: &Repo, name: Option<&str>, start: Option<&str>, delete: bool) -> Result<()> {
    let Some(name) = name else {
        let head = repo.head()?;
        for (full, _) in repo.refs("refs/heads")? {
            let branch = full.trim_start_matches("refs/heads/");
            if head == Head::Branch(branch.to_owned()) {
                println!("* {}", green(branch));
            } else {
                println!("  {branch}");
            }
        }
        return Ok(());
    };
    check_ref_name(name)?;
    let full = format!("refs/heads/{name}");
    let _lock = repo.lock()?;
    if delete {
        if let Some(holder) = repo.holder(name)? {
            if holder.dir == repo.dir {
                bail!("cannot delete {name}: it is checked out; switch to another branch first");
            }
            bail!("cannot delete {}", holder.refusal(name));
        }
        let was = repo
            .read_ref(&full)?
            .with_context(|| format!("no branch named {name} (see `baros branch`)"))?;
        repo.delete_ref(&full)?;
        eprintln!(
            "deleted branch {name} (was {}; `baros branch {name} {}` brings it back)",
            was.short(),
            was.short()
        );
        return Ok(());
    }
    repo.check_new_ref("refs/heads", name)?;
    let id = repo.resolve(start.unwrap_or("HEAD"))?;
    repo.write_ref(&full, &id)
}

/// Switches to a branch. A new one starts at HEAD, so nothing on disk changes and uncommitted
/// work comes along, as it does in git.
pub fn switch(repo: &Repo, name: &str, create: bool, local: Local) -> Result<()> {
    check_ref_name(name)?;
    let full = format!("refs/heads/{name}");
    if create {
        let _lock = repo.lock()?;
        repo.check_new_ref("refs/heads", name)?;
        if let Some(head) = repo.head_commit()? {
            repo.write_ref(&full, &head)?;
        }
        repo.set_head(&Head::Branch(name.to_owned()))?;
        eprintln!("switched to a new branch {name}");
        return Ok(());
    }
    let Some(target) = repo.read_ref(&full)? else {
        let near = repo
            .refs("refs/heads")?
            .into_iter()
            .map(|(full, _)| full["refs/heads/".len()..].to_owned())
            .find(|existing| clashes(existing, name));
        match near {
            Some(existing) => bail!("no branch named {name}; did you mean {existing}?"),
            None => bail!("no branch named {name} (create it with -c)"),
        }
    };
    let head = Head::Branch(name.to_owned());
    let again = repo.head()? == head;
    let free = || match repo.holder(name)? {
        Some(holder) if holder.dir != repo.dir => bail!(holder.refusal(name)),
        _ => Ok(()),
    };
    free()?;
    let files = flatten(repo, &repo.commit(&target)?.tree)?;
    place(repo, &files, &head, local, || {
        free()?;
        if repo.read_ref(&full)? != Some(target) {
            bail!(
                "{name} moved while switching; `baros switch --force {name}` checks out where it is now"
            );
        }
        Ok(())
    })?;
    if again {
        eprintln!("{name} checked out again");
    } else {
        eprintln!("switched to branch {name}");
    }
    Ok(())
}

/// Checks out a branch, run or commit. `HEAD` on a branch checks that branch out again rather
/// than the commit it points at, so `checkout --force HEAD` discards changes and the next
/// commit still lands on the branch.
pub fn checkout(repo: &Repo, rev: &str, local: Local) -> Result<()> {
    let branch = match repo.head()? {
        Head::Branch(current) if rev == "HEAD" => current,
        _ => rev.to_owned(),
    };
    if check_ref_name(&branch).is_ok() && repo.read_ref(&format!("refs/heads/{branch}"))?.is_some()
    {
        return switch(repo, &branch, false, local);
    }
    if let Some(run) = named_run(repo, rev)? {
        return checkout_run(repo, &run, local);
    }
    let target = repo.resolve(rev)?;
    let files = flatten(repo, &repo.commit(&target)?.tree)?;
    place(repo, &files, &Head::Detached(target), local, || Ok(()))?;
    eprintln!("HEAD is now at {}", target.short());
    Ok(())
}

/// The run `rev` names, unless a tag of that name comes first, as it does for every command.
pub(super) fn named_run(repo: &Repo, rev: &str) -> Result<Option<Run>> {
    let names_run = check_run_id(rev).is_ok()
        && repo.read_ref(&format!("refs/runs/{rev}"))?.is_some()
        && repo.read_ref(&format!("refs/tags/{rev}"))?.is_none();
    names_run.then(|| repo.run(rev)).transpose()
}

/// Checks out what a run left: its outputs when it kept any, otherwise the files it ran on,
/// uncommitted edits included, with HEAD detached at the version it started from, so the edits
/// show as changes to be committed.
fn checkout_run(repo: &Repo, run: &Run, local: Local) -> Result<()> {
    if let Some(output) = run.output {
        let files = flatten(repo, &repo.commit(&output)?.tree)?;
        place(repo, &files, &Head::Detached(output), local, || Ok(()))?;
        eprintln!(
            "HEAD is now at {}, with the outputs of run {}",
            output.short(),
            run.id
        );
        return Ok(());
    }
    let version = run.version.with_context(|| {
        format!(
            "run {} started before the first commit, so there is no version to check out",
            run.id
        )
    })?;
    let files = flatten(repo, &run.snapshot)?;
    place(repo, &files, &Head::Detached(version), local, || Ok(()))?;
    eprintln!(
        "HEAD is now at {}, with the files run {} ran on",
        version.short(),
        run.id
    );
    Ok(())
}

/// Checks out `files` and points HEAD at `head` under the same lock as the index, once `check`
/// passes there. A detached commit that nothing holds any more is named, with how to keep it.
fn place(
    repo: &Repo,
    files: &Snapshot,
    head: &Head,
    local: Local,
    check: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let left = abandoned(repo)?;
    remote::fill(repo, files)?;
    worktree::checkout(repo, files, local, || {
        check()?;
        repo.set_head(head)
    })?;
    if let Some(id) = left.filter(|id| Head::Detached(*id) != *head) {
        eprintln!(
            "warning: left {} behind, which no branch, tag or run holds; `baros branch <name> {}` keeps it",
            id.short(),
            id.short()
        );
    }
    Ok(())
}

/// The commit HEAD is detached at, when no branch, tag, remote branch or run reaches it.
fn abandoned(repo: &Repo) -> Result<Option<Id>> {
    let Head::Detached(id) = repo.head()? else {
        return Ok(None);
    };
    let mut tips = Vec::new();
    for prefix in ["refs/heads", "refs/tags", "refs/remotes"] {
        tips.extend(repo.refs(prefix)?.into_iter().map(|(_, id)| id));
    }
    for run in all_runs(repo)? {
        tips.extend(run.version.into_iter().chain(run.output));
    }
    for tree in repo.worktrees()? {
        if let Head::Detached(other) = tree.head
            && tree.dir != repo.dir
        {
            tips.push(other);
        }
    }
    Ok((!reachable(repo, tips)?.contains(&id)).then_some(id))
}

pub fn merge(repo: &Repo, rev: &str, prefer: Option<Side>) -> Result<()> {
    let theirs = repo.resolve(rev)?;
    let branch = current_branch(repo)?;
    let message = format!("Merge {rev} into {branch}");
    print_merged(merge_into_head(repo, &branch, &theirs, &message, prefer)?);
    Ok(())
}

pub fn tag(repo: &Repo, name: Option<&str>, rev: Option<&str>, delete: bool) -> Result<()> {
    let Some(name) = name else {
        for (full, _) in repo.refs("refs/tags")? {
            println!("{}", full.trim_start_matches("refs/tags/"));
        }
        return Ok(());
    };
    check_ref_name(name)?;
    let full = format!("refs/tags/{name}");
    let _lock = repo.lock()?;
    if delete {
        let was = repo
            .read_ref(&full)?
            .with_context(|| format!("no tag named {name} (see `baros tag`)"))?;
        repo.delete_ref(&full)?;
        eprintln!(
            "deleted tag {name} (was {}; `baros tag {name} {}` brings it back)",
            was.short(),
            was.short()
        );
        return Ok(());
    }
    repo.check_new_ref("refs/tags", name)?;
    let id = repo.resolve(rev.unwrap_or("HEAD"))?;
    repo.write_ref(&full, &id)
}
