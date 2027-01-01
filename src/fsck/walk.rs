//! Every object below a set of roots, each read and hashed once. Structured objects are read
//! level by level, a whole level on every core; the chunks they name are hashed at the end, all
//! of them on every core, since they hold nearly all the bytes.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::iter;
use std::path::Path;

use anyhow::Result;

use crate::fs::open_regular;
use crate::id::Id;
use crate::object::{Commit, FileRef, Kind, List, MAX_OBJECT, Run, Tree};
use crate::pool;
use crate::repo::Repo;

/// What the sources that reach an object say about its chunks, as bits.
pub type Reach = u8;
/// Remote-tracking branches, tags and runs, which a fetch writes without their chunks.
pub const FETCHED: Reach = 1;
/// The index, whose chunks an add or a checkout stored here.
pub const INDEXED: Reach = 2;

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

/// The first source that reaches an object, and the file or directory it belongs to, empty for
/// commits, runs and the trees at their top.
#[derive(Clone)]
pub struct Via {
    pub source: usize,
    pub path: String,
}

impl Via {
    fn below(&self, name: &str) -> Via {
        let path = match (self.path.as_str(), name) {
            (path, "") => path.to_owned(),
            ("", name) => name.to_owned(),
            (path, name) => format!("{path}/{name}"),
        };
        Via {
            source: self.source,
            path,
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

pub struct Fault {
    pub via: Via,
    pub what: &'static str,
    pub id: Id,
    pub damage: Damage,
}

pub struct Chunk {
    pub len: u64,
    pub via: Via,
    /// Every source that reaches it, not only the first.
    pub reach: Reach,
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

pub type Root = (Link, Via, Reach);

/// Checks everything below the roots of each tier. Tiers are walked one after another, so an
/// object that sources of several tiers reach is charged to one of the earliest. An object
/// reached again with reach bits it lacks is read again to pass them down, but counted and
/// reported once.
pub fn walk(repo: &Repo, tiers: impl IntoIterator<Item = Vec<Root>>) -> Walked {
    let mut walk = Walk {
        repo,
        seen: HashMap::new(),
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

struct Visit {
    id: Id,
    node: Node,
    via: Via,
    reach: Reach,
    first: bool,
}

struct Walk<'a> {
    repo: &'a Repo,
    seen: HashMap<(Id, Node), Reach>,
    level: Vec<Visit>,
    chunks: HashMap<Id, Chunk>,
    walked: Walked,
}

impl Walk<'_> {
    fn follow(&mut self, links: impl IntoIterator<Item = Root>) {
        for (link, via, reach) in links {
            match link {
                Link::Object(id, node) => self.visit(id, node, via, reach),
                Link::Chunk(id, len) => match self.chunks.entry(id) {
                    Entry::Vacant(e) => {
                        e.insert(Chunk { len, via, reach });
                    }
                    Entry::Occupied(mut e) => e.get_mut().reach |= reach,
                },
            }
        }
    }

    fn visit(&mut self, id: Id, node: Node, via: Via, reach: Reach) {
        let (reach, first) = match self.seen.entry((id, node)) {
            Entry::Vacant(e) => (*e.insert(reach), true),
            Entry::Occupied(mut e) => {
                let new = reach & !*e.get();
                if new == 0 {
                    return;
                }
                *e.get_mut() |= new;
                (new, false)
            }
        };
        self.level.push(Visit {
            id,
            node,
            via,
            reach,
            first,
        });
    }

    fn structure(&mut self) {
        let repo = self.repo;
        while !self.level.is_empty() {
            let level = std::mem::take(&mut self.level);
            let read = pool::map(pool::cores(), &level, |v| links(repo, &v.id, v.node));
            for (visit, read) in level.into_iter().zip(read) {
                match read {
                    Ok(links) => {
                        self.walked.objects += usize::from(visit.first);
                        let below = links
                            .into_iter()
                            .map(|(link, name)| (link, visit.via.below(&name), visit.reach));
                        self.follow(below);
                    }
                    Err(damage) if visit.first => {
                        self.fault(visit.via, visit.node.name(), visit.id, damage)
                    }
                    Err(_) => {}
                }
            }
        }
    }

    /// Hashes every chunk in id order, which reads the fan-out directories one after another.
    fn chunks(mut self) -> Walked {
        let mut chunks: Vec<(Id, Chunk)> = std::mem::take(&mut self.chunks).into_iter().collect();
        chunks.sort_unstable_by_key(|&(id, _)| id);
        let repo = self.repo;
        let checked = pool::map(pool::cores(), &chunks, |(id, chunk)| {
            check_chunk(repo, id, chunk.len)
        });
        for ((id, chunk), checked) in chunks.into_iter().zip(checked) {
            match checked {
                Ok(()) => {
                    self.walked.objects += 1;
                    self.walked.bytes += chunk.len;
                }
                Err(Damage::Missing) => self.walked.absent.push((id, chunk)),
                Err(damage) => self.fault(chunk.via, "chunk", id, damage),
            }
        }
        self.walked
    }

    fn fault(&mut self, via: Via, what: &'static str, id: Id, damage: Damage) {
        if !matches!(damage, Damage::Missing) {
            self.walked.objects += 1;
        }
        self.walked.faults.push(Fault {
            via,
            what,
            id,
            damage,
        });
    }
}

/// What an object links to, each with its name below the object: a tree entry's name, or empty.
fn links(repo: &Repo, id: &Id, node: Node) -> Result<Vec<(Link, String)>, Damage> {
    let bytes = read(repo, id)?;
    decode(node, &bytes).map_err(|e| Damage::Undecodable(format!("{e:#}")))
}

/// Reads a structured object and checks its hash. None is larger than [`MAX_OBJECT`], so one
/// byte more than that is enough to tell a file is not the object it is named after.
fn read(repo: &Repo, id: &Id) -> Result<Vec<u8>, Damage> {
    let Some(file) = open_whole(repo, id)? else {
        return from_delta(repo, id);
    };
    let mut bytes = Vec::new();
    file.take(MAX_OBJECT + 1)
        .read_to_end(&mut bytes)
        .map_err(damage)?;
    if Id::of(&bytes) != *id {
        return Err(Damage::Corrupt);
    }
    Ok(bytes)
}

/// Hashes a chunk up to one byte past the length its list gives, which tells a longer file apart.
fn check_chunk(repo: &Repo, id: &Id, len: u64) -> Result<(), Damage> {
    let Some(file) = open_whole(repo, id)? else {
        return from_delta(repo, id).map(drop);
    };
    if Id::of_reader(file.take(len.saturating_add(1))).map_err(damage)? != *id {
        return Err(Damage::Corrupt);
    }
    Ok(())
}

/// The whole form of a stored object, or `None` when the store reads its delta form instead:
/// the whole file is absent, or empty beside a delta, as a crash before its bytes reached the
/// disk leaves it.
fn open_whole(repo: &Repo, id: &Id) -> Result<Option<File>, Damage> {
    let file = match open(&repo.store.path(id)) {
        Err(Damage::Missing) => return Ok(None),
        file => file?,
    };
    let empty = file.metadata().map_err(damage)?.len() == 0;
    if empty && *id != Id::of(b"") && repo.store.has_delta(id) {
        return Ok(None);
    }
    Ok(Some(file))
}

/// Reads the delta form of an object and decodes it, which reads and checks the objects its
/// base is made of as well.
fn from_delta(repo: &Repo, id: &Id) -> Result<Vec<u8>, Damage> {
    let mut frame = Vec::new();
    open(&repo.store.delta_path(id))?
        .take(MAX_OBJECT)
        .read_to_end(&mut frame)
        .map_err(damage)?;
    repo.store
        .read_frame(id, &frame)
        .map_err(|e| Damage::Undecodable(format!("{e:#}")))
}

fn open(path: &Path) -> Result<File, Damage> {
    open_regular(path).map_err(damage)
}

fn damage(e: io::Error) -> Damage {
    if e.kind() == io::ErrorKind::NotFound {
        Damage::Missing
    } else {
        Damage::Unreadable(e.to_string())
    }
}

fn unnamed(link: Link) -> (Link, String) {
    (link, String::new())
}

fn decode(node: Node, bytes: &[u8]) -> Result<Vec<(Link, String)>> {
    Ok(match node {
        Node::Commit => {
            let Commit { tree, parents, .. } = Commit::decode(bytes)?;
            let parents = parents.into_iter().map(|p| Link::Object(p, Node::Commit));
            iter::once(Link::Object(tree, Node::Tree))
                .chain(parents)
                .map(unnamed)
                .collect()
        }
        Node::Tree => Tree::decode(bytes)?
            .entries
            .into_iter()
            .map(|e| (Link::file(&e.content), e.name))
            .collect(),
        Node::List => List::decode(bytes)?
            .chunks
            .into_iter()
            .map(|(id, len)| unnamed(Link::Chunk(id, len)))
            .collect(),
        Node::Run => {
            let run = Run::decode(bytes)?;
            let commits = run
                .version
                .into_iter()
                .chain(run.output)
                .map(|c| unnamed(Link::Object(c, Node::Commit)));
            let series = run
                .series
                .as_ref()
                .map(|s| (Link::file(s), "metric series".to_owned()));
            iter::once(unnamed(Link::Object(run.snapshot, Node::Tree)))
                .chain(commits)
                .chain(series)
                .collect()
        }
    })
}
