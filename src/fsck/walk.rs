//! Every object below a set of roots, each read and hashed once. Structured objects are read
//! level by level, a whole level on every core; the chunks they name are hashed at the end, all
//! of them on every core, since they hold nearly all the bytes.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::iter;

use anyhow::Result;

use crate::id::Id;
use crate::object::{Commit, FileRef, Kind, List, MAX_OBJECT, Run, Tree};
use crate::pool;
use crate::repo::Repo;

/// What a structured object is expected to be.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Node {
    Commit,
    Tree,
    List,
    Run,
}

impl Node {
    fn name(self) -> &'static str {
        match self {
            Node::Commit => "commit",
            Node::Tree => "tree",
            Node::List => "list",
            Node::Run => "run",
        }
    }
}

/// What a ref or an object points at: a structured object, or a chunk of file content and its
/// length.
pub enum Link {
    Object(Id, Node),
    Chunk(Id, u64),
}

impl Link {
    pub fn file(content: &FileRef) -> Link {
        match content.kind {
            Kind::Tree => Link::Object(content.id, Node::Tree),
            Kind::List => Link::Object(content.id, Node::List),
            Kind::Blob => Link::Chunk(content.id, content.size),
        }
    }
}

pub enum Damage {
    Missing,
    Corrupt,
    Unreadable(String),
    Undecodable(String),
}

impl fmt::Display for Damage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Damage::Missing => write!(f, "is missing"),
            Damage::Corrupt => write!(f, "is corrupt: its bytes no longer match its hash"),
            Damage::Unreadable(why) => write!(f, "cannot be read: {why}"),
            Damage::Undecodable(why) => write!(f, "does not decode: {why}"),
        }
    }
}

/// A damaged object, with the first source that reaches it.
pub struct Fault {
    pub source: usize,
    pub what: &'static str,
    pub id: Id,
    pub damage: Damage,
}

pub struct Chunk {
    pub len: u64,
    /// The first source that reaches it, and the highest numbered.
    pub first: usize,
    pub last: usize,
}

#[derive(Default)]
pub struct Walked {
    /// The objects found here, intact or not.
    pub objects: usize,
    /// The length of the chunks found intact.
    pub bytes: u64,
    pub faults: Vec<Fault>,
    /// Chunks that are not here, which is where a fetch leaves them.
    pub absent: Vec<(Id, Chunk)>,
}

/// Checks everything below the roots of each tier. A root comes with its source, a number the
/// caller gives. Tiers are walked one after another, so an object that sources of several tiers
/// reach is charged to one of the earliest.
pub fn walk(repo: &Repo, tiers: impl IntoIterator<Item = Vec<(Link, usize)>>) -> Walked {
    let mut walk = Walk {
        repo,
        seen: HashSet::new(),
        level: Vec::new(),
        chunks: HashMap::new(),
        walked: Walked::default(),
    };
    for roots in tiers {
        walk.follow(roots);
        walk.structure();
    }
    walk.chunks()
}

struct Walk<'a> {
    repo: &'a Repo,
    seen: HashSet<(Id, Node)>,
    level: Vec<(Id, Node, usize)>,
    chunks: HashMap<Id, Chunk>,
    walked: Walked,
}

impl Walk<'_> {
    fn follow(&mut self, links: impl IntoIterator<Item = (Link, usize)>) {
        for (link, source) in links {
            match link {
                Link::Object(id, node) => {
                    if self.seen.insert((id, node)) {
                        self.level.push((id, node, source));
                    }
                }
                Link::Chunk(id, len) => {
                    let chunk = self.chunks.entry(id).or_insert(Chunk {
                        len,
                        first: source,
                        last: source,
                    });
                    chunk.last = chunk.last.max(source);
                }
            }
        }
    }

    fn structure(&mut self) {
        let repo = self.repo;
        while !self.level.is_empty() {
            let level = std::mem::take(&mut self.level);
            let read = pool::map(pool::cores(), &level, |&(id, node, _)| {
                links(repo, &id, node)
            });
            for (&(id, node, source), read) in level.iter().zip(read) {
                match read {
                    Ok(links) => {
                        self.walked.objects += 1;
                        self.follow(links.into_iter().map(|link| (link, source)));
                    }
                    Err(damage) => self.fault(source, node.name(), id, damage),
                }
            }
        }
    }

    /// Hashes every chunk in id order, which reads the fan-out directories one after another.
    fn chunks(mut self) -> Walked {
        let mut chunks: Vec<(Id, Chunk)> = std::mem::take(&mut self.chunks).into_iter().collect();
        chunks.sort_unstable_by_key(|&(id, _)| id);
        let repo = self.repo;
        let checked = pool::map(pool::cores(), &chunks, |(id, _)| check_chunk(repo, id));
        for ((id, chunk), checked) in chunks.into_iter().zip(checked) {
            match checked {
                Ok(()) => {
                    self.walked.objects += 1;
                    self.walked.bytes += chunk.len;
                }
                Err(Damage::Missing) => self.walked.absent.push((id, chunk)),
                Err(damage) => self.fault(chunk.first, "chunk", id, damage),
            }
        }
        self.walked
    }

    fn fault(&mut self, source: usize, what: &'static str, id: Id, damage: Damage) {
        if !matches!(damage, Damage::Missing) {
            self.walked.objects += 1;
        }
        self.walked.faults.push(Fault {
            source,
            what,
            id,
            damage,
        });
    }
}

fn links(repo: &Repo, id: &Id, node: Node) -> Result<Vec<Link>, Damage> {
    let bytes = read(repo, id)?;
    decode(node, &bytes).map_err(|e| Damage::Undecodable(format!("{e:#}")))
}

/// Reads a structured object and checks its hash. None is larger than [`MAX_OBJECT`], so one
/// byte more than that is enough to tell a file is not the object it is named after.
fn read(repo: &Repo, id: &Id) -> Result<Vec<u8>, Damage> {
    let mut bytes = Vec::new();
    File::open(repo.store.path(id))
        .and_then(|file| file.take(MAX_OBJECT + 1).read_to_end(&mut bytes))
        .map_err(damage)?;
    if Id::of(&bytes) != *id {
        return Err(Damage::Corrupt);
    }
    Ok(bytes)
}

fn check_chunk(repo: &Repo, id: &Id) -> Result<(), Damage> {
    let file = File::open(repo.store.path(id)).map_err(damage)?;
    if Id::of_reader(file).map_err(damage)? != *id {
        return Err(Damage::Corrupt);
    }
    Ok(())
}

fn damage(e: io::Error) -> Damage {
    if e.kind() == io::ErrorKind::NotFound {
        Damage::Missing
    } else {
        Damage::Unreadable(e.to_string())
    }
}

fn decode(node: Node, bytes: &[u8]) -> Result<Vec<Link>> {
    Ok(match node {
        Node::Commit => {
            let Commit { tree, parents, .. } = Commit::decode(bytes)?;
            let parents = parents.into_iter().map(|p| Link::Object(p, Node::Commit));
            iter::once(Link::Object(tree, Node::Tree))
                .chain(parents)
                .collect()
        }
        Node::Tree => Tree::decode(bytes)?
            .entries
            .iter()
            .map(|e| Link::file(&e.content))
            .collect(),
        Node::List => List::decode(bytes)?
            .chunks
            .into_iter()
            .map(|(id, len)| Link::Chunk(id, len))
            .collect(),
        Node::Run => {
            let run = Run::decode(bytes)?;
            let commits = run
                .version
                .into_iter()
                .chain(run.output)
                .map(|c| Link::Object(c, Node::Commit));
            iter::once(Link::Object(run.snapshot, Node::Tree))
                .chain(commits)
                .chain(run.series.as_ref().map(Link::file))
                .collect()
        }
    })
}
