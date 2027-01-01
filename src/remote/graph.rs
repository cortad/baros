//! How objects point at each other, which is what pushing and fetching walk.

use std::collections::HashSet;

use anyhow::{Context, Result};

use crate::id::Id;
use crate::object::{Kind, List, Run};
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
            .map(|e| {
                let node = match e.content.kind {
                    Kind::Tree => Node::Tree,
                    Kind::List => Node::List,
                    Kind::Blob => Node::Chunk,
                };
                (e.content.id, node)
            })
            .collect(),
        Node::List => List::decode(&repo.store.read(id)?)?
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
            if let Some(series) = run.series {
                out.push((
                    series.id,
                    if series.kind == Kind::List {
                        Node::List
                    } else {
                        Node::Chunk
                    },
                ));
            }
            out
        }
        Node::Chunk => Vec::new(),
    })
}

pub(super) fn names(keys: Vec<String>, prefix: &str) -> HashSet<String> {
    keys.into_iter()
        .filter_map(|k| k.strip_prefix(prefix).map(str::to_owned))
        .collect()
}
