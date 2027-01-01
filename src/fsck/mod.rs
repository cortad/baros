//! Whether every object the refs and the index reach is here, intact and decodable.

mod walk;

use anyhow::Result;

use crate::fs::files_below;
use crate::index::Index;
use crate::repo::{Head, Repo};
use walk::{Damage, Fault, Link, Node, Walked};

/// The refs the walk starts from, with what each kind names.
const REFS: [(&str, Node); 4] = [
    ("refs/heads", Node::Commit),
    ("refs/tags", Node::Commit),
    ("refs/remotes", Node::Commit),
    ("refs/runs", Node::Run),
];

pub struct Report {
    /// The refs checked, HEAD among them when it names a commit itself.
    pub refs: usize,
    /// The objects found here, intact or not.
    pub objects: usize,
    /// The length of the chunks found intact.
    pub bytes: u64,
    /// How many chunks a fetch left on the remote, and their length.
    pub not_downloaded: (usize, u64),
    /// One line each, starting with the ref, HEAD or index that reaches it.
    pub problems: Vec<String>,
}

/// Checks the repository. A chunk that is not here is missing with `full`, when the index names
/// it, since a checkout brings in the chunks of every file it writes, or when no remote is
/// configured that could bring it in. Otherwise a fetch left it on the remote.
pub fn fsck(repo: &Repo, full: bool) -> Result<Report> {
    let mut problems = Vec::new();
    let mut sources = Vec::new();
    let mut from_refs = Vec::new();
    for (name, link) in refs(repo, &mut problems)? {
        from_refs.push((link, sources.len()));
        sources.push(name);
    }
    let index = sources.len();
    sources.push("index".to_owned());
    let from_index = match Index::load(repo) {
        Ok(loaded) => loaded
            .entries
            .values()
            .map(|e| (Link::file(&e.leaf.content), index))
            .collect(),
        Err(e) => {
            problems.push(format!("{e:#}"));
            Vec::new()
        }
    };
    let strict = full || repo.config()?.names("remote", "url").is_empty();

    let Walked {
        objects,
        bytes,
        mut faults,
        absent,
    } = walk::walk(repo, [from_refs, from_index]);
    let (left, missing): (Vec<_>, Vec<_>) = absent
        .into_iter()
        .partition(|(_, chunk)| !strict && chunk.last != index);
    faults.extend(missing.into_iter().map(|(id, chunk)| Fault {
        source: chunk.first,
        what: "chunk",
        id,
        damage: Damage::Missing,
    }));
    problems.extend(
        faults
            .iter()
            .map(|f| format!("{}: {} {} {}", sources[f.source], f.what, f.id, f.damage)),
    );
    Ok(Report {
        refs: index,
        objects,
        bytes,
        not_downloaded: (left.len(), left.iter().map(|(_, chunk)| chunk.len).sum()),
        problems,
    })
}

/// Every ref with what it names, and HEAD when it names a commit itself. One that cannot be
/// read is a problem, and the rest are still checked.
fn refs(repo: &Repo, problems: &mut Vec<String>) -> Result<Vec<(String, Link)>> {
    let mut out = Vec::new();
    match repo.head() {
        Ok(Head::Detached(id)) => out.push(("HEAD".to_owned(), Link::Object(id, Node::Commit))),
        Ok(Head::Branch(_)) => {}
        Err(e) => problems.push(format!("{e:#}")),
    }
    for (prefix, node) in REFS {
        for name in files_below(&repo.common, prefix)? {
            match repo.read_listed_ref(&name) {
                Ok(Some(id)) => out.push((name, Link::Object(id, node))),
                Ok(None) => {}
                Err(e) => problems.push(format!("{e:#}")),
            }
        }
    }
    Ok(out)
}
