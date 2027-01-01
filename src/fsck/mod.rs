//! Whether every object the refs and the index reach is here, intact and decodable.

mod walk;

use anyhow::Result;

use crate::fs::lenient_files_below;
use crate::index::Index;
use crate::repo::{Head, Repo};
use walk::{Damage, FETCHED, Fault, INDEXED, Link, Node, Reach, Root, Via, Walked};

/// The refs the walk starts from, with what each kind names and says about its chunks.
const REFS: [(&str, Node, Reach); 4] = [
    ("refs/heads", Node::Commit, 0),
    ("refs/tags", Node::Commit, FETCHED),
    ("refs/remotes", Node::Commit, FETCHED),
    ("refs/runs", Node::Run, FETCHED),
];

pub struct Report {
    /// The refs checked, HEAD among them when it names a commit itself.
    pub refs: usize,
    /// The objects found here, intact or not.
    pub objects: usize,
    /// The length of the chunks found intact.
    pub bytes: u64,
    /// How many chunks are not stored here but may be on a remote, and their length.
    pub not_stored: (usize, u64),
    /// One line each, starting with the ref, HEAD or index that reaches it.
    pub problems: Vec<String>,
}

/// Checks the repository without asking any remote. A chunk that is not here may have been left
/// on the remote by a fetch only when a remote is configured, a remote-tracking branch, tag or
/// run reaches it, and the index does not name it, since an add or a checkout stores the chunks
/// of every file it records. Any other chunk that is not here, and every one with `full`, is
/// missing.
pub fn fsck(repo: &Repo, full: bool) -> Result<Report> {
    let mut problems = Vec::new();
    let mut sources = Vec::new();
    let from_refs = ref_roots(refs(repo, &mut problems), &mut sources);
    let refs = sources.len();
    sources.push("index".to_owned());
    let from_index = index_roots(repo, refs, &mut problems);
    let strict = full || repo.config()?.names("remote", "url").is_empty();

    let Walked {
        objects,
        bytes,
        mut faults,
        absent,
    } = walk::walk(repo, [from_refs, from_index]);
    let (left, missing): (Vec<_>, Vec<_>) = absent
        .into_iter()
        .partition(|(_, chunk)| !strict && chunk.reach == FETCHED);
    faults.extend(missing.into_iter().map(|(id, chunk)| Fault {
        via: chunk.via,
        what: "chunk",
        id,
        damage: Damage::Missing,
    }));
    problems.extend(faults.iter().map(|f| describe(&sources, f)));
    Ok(Report {
        refs,
        objects,
        bytes,
        not_stored: (left.len(), left.iter().map(|(_, chunk)| chunk.len).sum()),
        problems,
    })
}

/// Makes each ref a source of its own, numbered after those already in `sources`.
fn ref_roots(found: Vec<(String, Link, Reach)>, sources: &mut Vec<String>) -> Vec<Root> {
    found
        .into_iter()
        .map(|(name, link, reach)| {
            let via = Via {
                source: sources.len(),
                path: String::new(),
            };
            sources.push(name);
            (link, via, reach)
        })
        .collect()
}

fn describe(sources: &[String], fault: &Fault) -> String {
    let source = &sources[fault.via.source];
    let place = match fault.via.path.as_str() {
        "" => source.clone(),
        path => format!("{source}: {path}"),
    };
    format!("{place}: {} {} {}", fault.what, fault.id, fault.damage)
}

/// Every ref with what it names, and HEAD when it names a commit itself. One that cannot be
/// read or listed is a problem, and the rest are still checked.
fn refs(repo: &Repo, problems: &mut Vec<String>) -> Vec<(String, Link, Reach)> {
    let mut out = Vec::new();
    match repo.head() {
        Ok(Head::Detached(id)) => out.push(("HEAD".to_owned(), Link::Object(id, Node::Commit), 0)),
        Ok(Head::Branch(_)) => {}
        Err(e) => problems.push(format!("{e:#}")),
    }
    for (prefix, node, reach) in REFS {
        let (names, failed) = lenient_files_below(&repo.common, prefix);
        for (dir, e) in failed {
            let dir = dir.strip_prefix(&repo.common).unwrap_or(&dir);
            problems.push(format!("cannot list {}: {e}", dir.display()));
        }
        for name in names {
            match repo.read_listed_ref(&name) {
                Ok(Some(id)) => out.push((name, Link::Object(id, node), reach)),
                Ok(None) => {}
                Err(e) => problems.push(format!("{e:#}")),
            }
        }
    }
    out
}

/// Every file the index names, all of them charged to `source`.
fn index_roots(repo: &Repo, source: usize, problems: &mut Vec<String>) -> Vec<Root> {
    match Index::load(repo) {
        Ok(loaded) => loaded
            .entries
            .into_iter()
            .map(|(path, e)| {
                let via = Via { source, path };
                (Link::file(&e.leaf.content), via, INDEXED)
            })
            .collect(),
        Err(e) => {
            problems.push(format!("{e:#}"));
            Vec::new()
        }
    }
}
