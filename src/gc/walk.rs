//! Finding every object that roots reach, in a store here or on a remote.

use std::collections::HashSet;

use anyhow::{Context, Result, bail};

use crate::id::Id;
use crate::links::{Node, links};
use crate::pool;

/// Every object reachable from `roots`, level by level, reading each object through `read` on
/// up to `threads` threads. `read` returns `None` for an object that is not there. A chunk list
/// may be missing, since a push leaves the lists of runs' edits behind and then so does a fetch,
/// and a chunk is never read. Any other missing object stops the walk: what it points at could
/// not be told from garbage. An object is walked once for each thing it is reached as, since a
/// file's bytes can spell a chunk list.
pub fn reachable(
    roots: Vec<(Id, Node)>,
    threads: usize,
    read: impl Fn(&Id) -> Result<Option<Vec<u8>>> + Sync,
) -> Result<HashSet<Id>> {
    let mut seen = HashSet::new();
    let mut level = roots;
    while !level.is_empty() {
        level.retain(|pair| seen.insert(*pair) && pair.1 != Node::Chunk);
        let found = pool::map(threads, &level, |(id, node)| -> Result<Vec<(Id, Node)>> {
            match read(id)? {
                Some(bytes) => links(&bytes, *node)
                    .with_context(|| format!("{} is not a {}", id.short(), node.name())),
                None if *node == Node::List => Ok(Vec::new()),
                None => bail!("{} {id} is not stored here", node.name()),
            }
        });
        let mut next = Vec::new();
        for children in found {
            next.extend(children?);
        }
        level = next;
    }
    Ok(seen.into_iter().map(|(id, _)| id).collect())
}
