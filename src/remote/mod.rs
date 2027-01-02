mod dir;
mod fetch;
mod fill;
mod graph;
mod push;
mod s3;
mod sent;
mod withheld;

pub use fetch::{Fetched, clone, fetch, merge_fetched};
pub use fill::{fill, fill_lists};
pub use push::push;
pub use withheld::refuse_delete;

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::repo::Repo;

/// The key `baros remote add` writes when it prepares a location. Opening a location without
/// it fails, so a mistyped path or prefix is an error instead of a new, empty remote.
const MARKER: &str = "baros";

/// Shared storage for a repository: a directory (a local disk, a cluster filesystem, a mounted
/// volume) or an S3-compatible bucket. It holds the same objects and refs as `.baros` does,
/// under the same keys, so any machine that can reach it can read and write the history.
pub trait Remote: Sync {
    /// The bytes under `key`, or `None` when there are none.
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;
    /// Stores an object. Object keys are hashes of their bytes, so a key that already holds
    /// these bytes is left as it is. A key that holds anything else was planted or damaged, and
    /// is overwritten: readers refuse the wrong copy, so only a writer can repair it.
    fn put(&self, key: &str, bytes: &[u8]) -> Result<Put>;
    /// Removes an object a failed push created. A key that does not exist is not an error.
    fn delete(&self, key: &str) -> Result<()>;
    /// Whether `key` exists, without reading it.
    fn exists(&self, key: &str) -> Result<bool>;
    /// Every key that starts with `prefix`.
    fn list(&self, prefix: &str) -> Result<Vec<String>>;
    /// Sets `key` to `new` only if it holds `old` right now (`None`: if it does not exist).
    /// Returns false when another writer got there first. This is how refs move: every writer
    /// that lost the race learns it, and no update is ever silently overwritten.
    fn swap(&self, key: &str, old: Option<&[u8]>, new: &[u8]) -> Result<bool>;
}

/// What [`Remote::put`] found under the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Put {
    /// Nothing: this call created it.
    Created,
    /// These bytes already.
    Present,
    /// Other bytes, now overwritten with these.
    Replaced,
}

/// Opens a remote that `baros remote add` prepared. `hint` says what to check when there is
/// none, which differs between a remote this repository knows and one being cloned.
pub fn open(url: &str, hint: &str) -> Result<Box<dyn Remote>> {
    let remote = connect(url)?;
    if remote.get(MARKER)?.is_none() {
        bail!("no baros remote at {url}; {hint}");
    }
    Ok(remote)
}

/// What to check when a configured remote holds no repository any more.
pub fn missing_hint(url: &str) -> &'static str {
    if url.starts_with("s3://") {
        "check the bucket and the prefix"
    } else {
        "check that it is reachable from here, for example that its volume is mounted"
    }
}

fn connect(url: &str) -> Result<Box<dyn Remote>> {
    match url.strip_prefix("s3://") {
        Some(location) => Ok(Box::new(s3::Bucket::open(location)?)),
        None => Ok(Box::new(dir::Dir::new(url))),
    }
}

/// A remote location as typed, made independent of where later commands run: a path becomes
/// absolute, and a bucket stays as it is.
pub fn resolve(url: &str, cwd: &Path) -> Result<String> {
    if url.starts_with("s3://") {
        return Ok(url.to_owned());
    }
    if url.contains("://") && !url.starts_with("file://") {
        bail!("remotes are paths or s3:// URLs (got {url})");
    }
    let path = std::path::absolute(cwd.join(url.trim_start_matches("file://")))?;
    path.to_str()
        .map(str::to_owned)
        .context("remote paths must be UTF-8")
}

/// Prepares `url` to hold a repository and returns it resolved, with whether it was new. A
/// bucket must honour both conditional writes refs move by; a directory is created if needed.
pub fn create(url: &str, cwd: &Path) -> Result<(String, bool)> {
    let url = resolve(url, cwd)?;
    match url.strip_prefix("s3://") {
        Some(location) => s3::Bucket::open(location)?.verify()?,
        None => std::fs::create_dir_all(&url).with_context(|| format!("cannot create {url}"))?,
    }
    let created = connect(&url)?.swap(MARKER, None, b"baros remote 1\n")?;
    Ok((url, created))
}

pub fn url(repo: &Repo, name: &str) -> Result<String> {
    repo.config()?
        .get(&format!("remote.{name}.url"))
        .map(str::to_owned)
        .with_context(|| {
            format!("no remote named {name} (add one with `baros remote add {name} <url>`)")
        })
}

/// The remote a command names, or when it names none, `origin` or the only one there is.
pub fn named(repo: &Repo, name: Option<&str>) -> Result<String> {
    match name {
        Some(name) => Ok(name.to_owned()),
        None => default_name(repo),
    }
}

fn default_name(repo: &Repo) -> Result<String> {
    let config = repo.config()?;
    let names = config.names("remote", "url");
    if names.contains(&"origin") {
        return Ok("origin".to_owned());
    }
    match names[..] {
        [only] => Ok(only.to_owned()),
        [] => bail!("this repository has no remote (add one with `baros remote add origin <url>`)"),
        _ => bail!("this repository has several remotes; name the one to use"),
    }
}
