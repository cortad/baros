use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};

use crate::history;
use crate::output::{clean, count, green, red, size};
use crate::repo::{Head, Repo};
use crate::worktree::{self, Change};

pub fn init(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).with_context(|| format!("cannot create {}", path.display()))?;
    let repo = Repo::init(path)?;
    println!(
        "initialized an empty baros repository in {}",
        repo.dir.display()
    );
    Ok(())
}

pub fn add(repo: &Repo, cwd: &Path, paths: &[String]) -> Result<()> {
    let added = worktree::add(repo, &worktree::specs(repo, cwd, paths)?)?;
    if added.files > 0 || added.removed > 0 {
        let mut line = format!(
            "staged {} ({})",
            count(added.files, "file"),
            size(added.bytes)
        );
        if added.removed > 0 {
            line.push_str(&format!(", {} removed", added.removed));
        }
        eprintln!("{line}");
    }
    for path in &added.restaged {
        eprintln!("warning: {path} was staged by another process meanwhile; its version stays");
    }
    match added.links.as_slice() {
        [] => {}
        [link] => eprintln!(
            "left out the symbolic link {}: baros does not track links, so a clone will not have it",
            clean(link)
        ),
        [first, ..] => eprintln!(
            "left out {} symbolic links, such as {}: baros does not track links, so a clone will not have them (see `baros status`)",
            added.links.len(),
            clean(first)
        ),
    }
    Ok(())
}

fn code(change: Change) -> char {
    match change {
        Change::Added => 'A',
        Change::Modified => 'M',
        Change::Deleted => 'D',
    }
}

fn word(change: Change) -> &'static str {
    match change {
        Change::Added => "new file:",
        Change::Modified => "modified:",
        Change::Deleted => "deleted: ",
    }
}

pub fn status(repo: &Repo, short: bool) -> Result<()> {
    let status = worktree::status(repo)?;
    if short {
        let mut lines: BTreeMap<&str, [char; 2]> = BTreeMap::new();
        for (change, path) in &status.staged {
            lines.entry(path).or_insert([' '; 2])[0] = code(*change);
        }
        for (change, path) in &status.unstaged {
            lines.entry(path).or_insert([' '; 2])[1] = code(*change);
        }
        for (path, [staged, unstaged]) in lines {
            println!("{staged}{unstaged} {path}");
        }
        for path in &status.untracked {
            println!("?? {}", clean(path));
        }
        return Ok(());
    }

    match repo.head()? {
        Head::Branch(branch) => println!("On branch {branch}"),
        Head::Detached(id) => println!("HEAD detached at {}", id.short()),
    }
    if !status.staged.is_empty() {
        println!("\nChanges to be committed:");
        for (change, path) in &status.staged {
            println!("\t{}", green(&format!("{} {path}", word(*change))));
        }
    }
    if !status.unstaged.is_empty() {
        println!("\nChanges not staged for commit:");
        for (change, path) in &status.unstaged {
            println!("\t{}", red(&format!("{} {path}", word(*change))));
        }
    }
    if !status.untracked.is_empty() {
        println!("\nUntracked files:");
        for path in &status.untracked {
            println!("\t{}", red(&clean(path)));
        }
    }
    if !status.links.is_empty() {
        println!("\nSymbolic links, which baros does not track or push:");
        for path in &status.links {
            println!("\t{}", clean(path));
        }
    }
    if status.is_clean() && status.untracked.is_empty() {
        println!("nothing to commit, working tree clean");
    }
    Ok(())
}

pub fn commit(repo: &Repo, message: &str) -> Result<()> {
    let id = history::commit(repo, message)?;
    let place = match repo.head()? {
        Head::Branch(branch) => branch,
        Head::Detached(_) => "detached HEAD".to_owned(),
    };
    println!(
        "[{place} {}] {}",
        id.short(),
        message.lines().next().unwrap_or("")
    );
    Ok(())
}
