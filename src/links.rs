//! How objects point at each other, which pushing, fetching and gc walk.

use anyhow::Result;

use crate::id::Id;
use crate::object::{Commit, Kind, List, Run, Tree};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Node {
    Commit,
    Tree,
    List,
    Chunk,
    Run,
}

impl Node {
    pub fn of(kind: Kind) -> Node {
        match kind {
            Kind::Tree => Node::Tree,
            Kind::List => Node::List,
            Kind::Blob => Node::Chunk,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Node::Commit => "commit",
            Node::Tree => "tree",
            Node::List => "chunk list",
            Node::Chunk => "chunk",
            Node::Run => "run record",
        }
    }
}

/// The objects that `bytes`, an object of kind `node`, points at, with what each is expected
/// to be. A chunk points at nothing.
pub fn links(bytes: &[u8], node: Node) -> Result<Vec<(Id, Node)>> {
    Ok(match node {
        Node::Commit => {
            let commit = Commit::decode(bytes)?;
            std::iter::once((commit.tree, Node::Tree))
                .chain(commit.parents.into_iter().map(|p| (p, Node::Commit)))
                .collect()
        }
        Node::Tree => Tree::decode(bytes)?
            .entries
            .into_iter()
            .map(|e| (e.content.id, Node::of(e.content.kind)))
            .collect(),
        Node::List => List::decode(bytes)?
            .chunks
            .into_iter()
            .map(|(c, _)| (c, Node::Chunk))
            .collect(),
        Node::Run => {
            let run = Run::decode(bytes)?;
            let mut out = vec![(run.snapshot, Node::Tree)];
            out.extend(
                run.version
                    .into_iter()
                    .chain(run.output)
                    .map(|c| (c, Node::Commit)),
            );
            if let Some(series) = run.series {
                out.push((series.id, Node::of(series.kind)));
            }
            out
        }
        Node::Chunk => Vec::new(),
    })
}
