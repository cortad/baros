//! How objects point at each other, which is what pushing and fetching walk.

use std::collections::HashSet;

use anyhow::{Context, Result};

use crate::id::Id;
use crate::object::{Kind, Run};
use crate::repo::Repo;

/// Enough parallel requests to keep a bucket busy; a local directory does not mind.
pub(super) const TRANSFERS: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Node {
    Commit,
    Tree,
    List,
    Chunk,
    Run,
}

impl Node {
    pub(super) fn of(kind: Kind) -> Node {
        match kind {
            Kind::Tree => Node::Tree,
            Kind::List => Node::List,
            Kind::Blob => Node::Chunk,
        }
    }
}

pub(super) fn object_key(id: &Id) -> String {
    let hex = id.to_string();
    format!("objects/{}/{}", &hex[..2], &hex[2..])
}

pub(super) fn parse_ref(bytes: &[u8], key: &str) -> Result<Id> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| Id::parse(s.trim_end()))
        .with_context(|| format!("the remote's {key} is corrupt"))
}

/// The objects an object points at, with what each is expected to be.
pub(super) fn children(repo: &Repo, id: &Id, node: Node) -> Result<Vec<(Id, Node)>> {
    Ok(match node {
        Node::Commit => {
            let commit = repo.commit(id)?;
            std::iter::once((commit.tree, Node::Tree))
                .chain(commit.parents.into_iter().map(|p| (p, Node::Commit)))
                .collect()
        }
        Node::Tree => repo
            .tree(id)?
            .entries
            .into_iter()
            .map(|e| (e.content.id, Node::of(e.content.kind)))
            .collect(),
        Node::List => repo
            .list(id)?
            .chunks
            .into_iter()
            .map(|(c, _)| (c, Node::Chunk))
            .collect(),
        Node::Run => {
            let run = Run::decode(&repo.store.read(id)?)?;
            let mut out = vec![(run.snapshot, Node::Tree)];
            out.extend(
                run.version
                    .into_iter()
                    .chain(run.output)
                    .map(|c| (c, Node::Commit)),
            );
            out.extend(
                run.series
                    .into_iter()
                    .chain(run.log)
                    .map(|file| (file.id, Node::of(file.kind))),
            );
            out
        }
        Node::Chunk => Vec::new(),
    })
}

/// Adds to `out` every object reachable from `roots` that is not in `known`, without entering
/// known objects or those `left_out` names. Chunks this repository never downloaded go to
/// `absent`: they came from a remote, and a push has to make sure its destination has them.
pub(super) fn collect(
    repo: &Repo,
    roots: &[(Id, Node)],
    known: &HashSet<Id>,
    left_out: &HashSet<Id>,
    out: &mut HashSet<Id>,
    absent: &mut Vec<Id>,
) -> Result<()> {
    let mut stack = roots.to_vec();
    while let Some((id, node)) = stack.pop() {
        if known.contains(&id) || left_out.contains(&id) || out.contains(&id) {
            continue;
        }
        if node == Node::Chunk && !repo.store.contains(&id) {
            absent.push(id);
            continue;
        }
        out.insert(id);
        stack.extend(children(repo, &id, node)?);
    }
    Ok(())
}

pub(super) fn names(keys: Vec<String>, prefix: &str) -> HashSet<String> {
    keys.into_iter()
        .filter_map(|k| k.strip_prefix(prefix).map(str::to_owned))
        .collect()
}
