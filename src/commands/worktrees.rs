use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ignore::WalkBuilder;

use crate::cli::WorktreeAction;
use crate::id::Id;
use crate::index::Index;
use crate::output::{clean, count};
use crate::remote;
use crate::repo::{DIR, Head, Repo, check_ref_name};
use crate::snapshot::flatten;
use crate::worktree::{self, Local};

pub fn worktree(repo: &Repo, cwd: &Path, action: Option<WorktreeAction>) -> Result<()> {
    match action {
        None | Some(WorktreeAction::List) => list(repo),
        Some(WorktreeAction::Add { path, rev, branch }) => {
            add(repo, &cwd.join(path), rev.as_deref(), branch.as_deref())
        }
        Some(WorktreeAction::Remove { path, force }) => remove(repo, &cwd.join(path), force),
    }
}

fn add(repo: &Repo, path: &Path, rev: Option<&str>, branch: Option<&str>) -> Result<()> {
    let (added, target) = {
        let _lock = repo.lock()?;
        if path.is_file() || fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some()) {
            bail!("{} already exists and is not empty", path.display());
        }
        if absolute(path).starts_with(&repo.common) {
            bail!(
                "{} is inside the repository's own directory",
                path.display()
            );
        }
        let (head, target, new) = choose(repo, path, rev, branch)?;
        fs::create_dir_all(path).with_context(|| format!("cannot create {}", path.display()))?;
        let added = repo.add_worktree(&fs::canonicalize(path)?, &head)?;
        if let (Head::Branch(name), true) = (&head, new) {
            repo.write_ref(&format!("refs/heads/{name}"), &target)?;
        }
        (added, target)
    };
    let shown = clean(&added.root.display().to_string());
    fill(&added, &target).with_context(|| {
        format!(
            "the working tree at {shown} was left unfinished; `baros worktree remove --force {shown}` takes it away"
        )
    })?;
    let place = match added.head()? {
        Head::Branch(name) => format!("on branch {name}"),
        Head::Detached(_) => "with HEAD detached".to_owned(),
    };
    eprintln!(
        "made a working tree at {shown} {place}, at {}",
        target.short()
    );
    Ok(())
}

/// Writes the files of `target` into a new working tree. HEAD already names the target, so
/// until the index is written every file looks staged for deletion; the directory was empty,
/// so there is nothing to keep.
fn fill(added: &Repo, target: &Id) -> Result<()> {
    let files = flatten(added, &added.commit(target)?.tree)?;
    remote::fill(added, &files)?;
    worktree::checkout(added, &files, Local::Discard, || Ok(()))
}

/// What a new working tree checks out, as git decides it: a branch made with `-b`, the branch
/// `rev` names, the revision `rev` names with HEAD detached, or with neither a branch named after
/// the directory, made at HEAD when it does not exist. The last value says whether the branch
/// is new. An existing branch must not be checked out anywhere else.
fn choose(
    repo: &Repo,
    path: &Path,
    rev: Option<&str>,
    branch: Option<&str>,
) -> Result<(Head, Id, bool)> {
    let existing = |name: &str| -> Result<Option<Id>> {
        if check_ref_name(name).is_err() {
            return Ok(None);
        }
        let id = repo.read_ref(&format!("refs/heads/{name}"))?;
        if id.is_some()
            && let Some(holder) = repo.holder(name)?
        {
            bail!(holder.refusal(name));
        }
        Ok(id)
    };
    let fresh = |name: &str, start: &str| -> Result<(Head, Id, bool)> {
        check_ref_name(name)?;
        repo.check_new_ref("refs/heads", name)?;
        Ok((Head::Branch(name.to_owned()), repo.resolve(start)?, true))
    };
    match (branch, rev) {
        (Some(name), start) => fresh(name, start.unwrap_or("HEAD")),
        (None, Some(rev)) => match existing(rev)? {
            Some(id) => Ok((Head::Branch(rev.to_owned()), id, false)),
            None => {
                let id = repo.resolve(rev)?;
                Ok((Head::Detached(id), id, false))
            }
        },
        (None, None) => {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| check_ref_name(n).is_ok())
                .with_context(|| {
                    format!(
                        "{} is no name for a branch; give one with -b",
                        path.display()
                    )
                })?;
            match existing(name)? {
                Some(id) => Ok((Head::Branch(name.to_owned()), id, false)),
                None => fresh(name, "HEAD"),
            }
        }
    }
}

fn list(repo: &Repo) -> Result<()> {
    let trees = repo.worktrees()?;
    let roots: Vec<String> = trees
        .iter()
        .map(|w| clean(&w.root.display().to_string()))
        .collect();
    let width = roots.iter().map(String::len).max().unwrap_or(0);
    for (tree, root) in trees.iter().zip(&roots) {
        let at = match &tree.head {
            Head::Branch(name) => {
                let id = repo.read_ref(&format!("refs/heads/{name}"))?;
                format!("{}  [{name}]", id.map_or("-".repeat(7), |id| id.short()))
            }
            Head::Detached(id) => format!("{}  (detached)", id.short()),
        };
        let gone = if tree.root.exists() {
            ""
        } else {
            "  not found; if it was moved, run any baros command in it, and if it was deleted, `baros worktree remove` forgets it"
        };
        println!("{root:<width$}  {at}{gone}");
    }
    Ok(())
}

fn remove(repo: &Repo, path: &Path, force: bool) -> Result<()> {
    let wanted = absolute(path);
    let trees = repo.worktrees()?;
    if trees[0].root == wanted {
        bail!("the main working tree holds the repository itself and cannot be removed");
    }
    let tree = trees
        .into_iter()
        .find(|w| w.root == wanted)
        .with_context(|| {
            format!(
                "{} is not a working tree of this repository (see `baros worktree list`)",
                path.display()
            )
        })?;
    if tree.root == repo.root {
        bail!("cannot remove the working tree this command runs in; run it from another one");
    }
    let shown = clean(&tree.root.display().to_string());
    let files = Repo::discover(&tree.root)
        .ok()
        .filter(|found| found.dir == tree.dir);
    if let Some(files) = &files {
        let _busy = files.lock_worktree()?;
        if !force {
            refuse_unsaved(files)?;
        }
        fs::remove_dir_all(&tree.root).with_context(|| format!("cannot delete {shown}"))?;
    }
    fs::remove_dir_all(&tree.dir).context("cannot forget the working tree")?;
    let kept = match tree.head {
        Head::Branch(name) => format!("; branch {name} stays"),
        Head::Detached(_) => String::new(),
    };
    match files {
        Some(_) => eprintln!("removed the working tree at {shown}{kept}"),
        None if tree.root.exists() => eprintln!(
            "forgot the working tree at {shown}{kept}; the directory no longer belonged to it and was left as it is"
        ),
        None => eprintln!("forgot the working tree at {shown}, which was gone{kept}"),
    }
    Ok(())
}

/// Refuses to delete a working tree that holds anything the repository could not give back:
/// changes to tracked files, or any file it does not track, ignored files included.
fn refuse_unsaved(tree: &Repo) -> Result<()> {
    let root = clean(&tree.root.display().to_string());
    if !worktree::status(tree)?.is_clean() {
        bail!("{root} has uncommitted changes; commit them, or pass --force to lose them");
    }
    let index = Index::load(tree)?;
    let mut untracked = Vec::new();
    for entry in WalkBuilder::new(&tree.root).standard_filters(false).build() {
        let entry = entry?;
        let rel = entry.path().strip_prefix(&tree.root)?;
        let tracked = rel.to_str().is_some_and(|p| index.entries.contains_key(p));
        if !entry.file_type().is_some_and(|t| t.is_dir()) && !tracked && rel != Path::new(DIR) {
            untracked.push(rel.display().to_string());
        }
    }
    if let Some(first) = untracked.first() {
        bail!(
            "{root} holds {} that baros does not track, such as {}; move them, or pass --force to delete them",
            count(untracked.len(), "file"),
            clean(first)
        );
    }
    Ok(())
}

/// `path` as the working tree list records it, also once its directory is gone.
fn absolute(path: &Path) -> PathBuf {
    if let Ok(real) = fs::canonicalize(path) {
        return real;
    }
    match (path.parent().map(fs::canonicalize), path.file_name()) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => path.to_owned(),
    }
}
