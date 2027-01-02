use std::collections::HashSet;

use anyhow::{Error, Result};

use super::graph::{Node, TRANSFERS, collect, object_key};
use super::{Put, Remote};
use crate::id::Id;
use crate::pool;
use crate::repo::Repo;

/// What a push has put on a remote: the objects it created there, and what the refs it has
/// written so far reach. A push that fails deletes every object it created that those refs do
/// not reach, so a refused or failed push leaves nothing new behind.
pub(super) struct Sent {
    pub bytes: u64,
    /// Objects the remote held with the wrong bytes, which this push overwrote.
    pub replaced: usize,
    created: Vec<Id>,
    reached: Vec<(Id, Node)>,
}

impl Sent {
    /// Uploads `ids`. When any upload fails, deletes the objects the others created.
    pub fn upload(repo: &Repo, remote: &dyn Remote, name: &str, ids: &[Id]) -> Result<Sent> {
        let results = pool::map(TRANSFERS, ids, |id| -> Result<(u64, Put)> {
            let bytes = repo.store.read(id)?;
            Ok((bytes.len() as u64, remote.put(&object_key(id), &bytes)?))
        });
        let mut sent = Sent {
            bytes: 0,
            replaced: 0,
            created: Vec::new(),
            reached: Vec::new(),
        };
        let mut failed = None;
        for (id, result) in ids.iter().zip(results) {
            match result {
                Ok((bytes, put)) => {
                    sent.bytes += bytes;
                    match put {
                        Put::Created => sent.created.push(*id),
                        Put::Replaced => sent.replaced += 1,
                        Put::Present => {}
                    }
                }
                Err(error) => failed = failed.or(Some(error)),
            }
        }
        match failed {
            Some(error) => Err(sent.undo(repo, remote, name, &HashSet::new(), error)),
            None => Ok(sent),
        }
    }

    /// Records a ref this push wrote, pointing at `root`: what it reaches stays on a failure.
    pub fn wrote(&mut self, root: (Id, Node)) {
        self.reached.push(root);
    }

    /// Deletes the objects this push created that no ref it wrote reaches, and returns `error`.
    /// When some cannot be deleted, the error says they are still on the remote.
    pub fn undo(
        self,
        repo: &Repo,
        remote: &dyn Remote,
        name: &str,
        known: &HashSet<Id>,
        error: Error,
    ) -> Error {
        let mut needed = HashSet::new();
        let walked = collect(
            repo,
            &self.reached,
            known,
            &HashSet::new(),
            &mut needed,
            &mut Vec::new(),
        );
        if let Err(cause) = walked {
            let count = self.created.len();
            return error.context(format!(
                "the {count} objects this push created on {name} are still there: cannot tell which its refs need: {cause:#}"
            ));
        }
        let stale: Vec<Id> = self
            .created
            .into_iter()
            .filter(|id| !needed.contains(id))
            .collect();
        let deleted = pool::map(TRANSFERS, &stale, |id| remote.delete(&object_key(id)));
        let left = deleted.iter().filter(|d| d.is_err()).count();
        match deleted.into_iter().find_map(Result::err) {
            None => error,
            Some(cause) => error.context(format!(
                "{left} objects this push created on {name} are still there: {cause:#}"
            )),
        }
    }
}
