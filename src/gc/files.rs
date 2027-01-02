//! The files in a store's objects directory, by the object each holds.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::fs::TEMP_PREFIX;
use crate::id::Id;
use crate::store::DELTA_SUFFIX;

/// A file that holds an object, whole or as a delta.
pub struct Held {
    pub id: Id,
    pub delta: bool,
    pub size: u64,
    pub path: PathBuf,
}

/// What an objects directory holds: objects, and the temporary files of writers that were
/// killed. Files with any other name are not baros's and are left out.
#[derive(Default)]
pub struct Listing {
    pub objects: Vec<Held>,
    pub temporary: Vec<(PathBuf, u64)>,
}

pub fn list(objects: &Path) -> Result<Listing> {
    let mut out = Listing::default();
    for fanout in read_dir(objects)? {
        let fanout = fanout?;
        let prefix = fanout.file_name();
        let Some(prefix) = prefix.to_str().filter(|p| p.len() == 2) else {
            continue;
        };
        if !fanout.file_type()?.is_dir() {
            continue;
        }
        for entry in read_dir(&fanout.path())? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if !meta.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with(TEMP_PREFIX) {
                out.temporary.push((entry.path(), meta.len()));
                continue;
            }
            let (rest, delta) = match name.strip_suffix(DELTA_SUFFIX) {
                Some(rest) => (rest, true),
                None => (name, false),
            };
            let hex = format!("{prefix}{rest}");
            if let Some(id) = Id::parse(&hex).filter(|id| id.to_string() == hex) {
                out.objects.push(Held {
                    id,
                    delta,
                    size: meta.len(),
                    path: entry.path(),
                });
            }
        }
    }
    Ok(out)
}

fn read_dir(dir: &Path) -> Result<impl Iterator<Item = io::Result<fs::DirEntry>>> {
    fs::read_dir(dir).with_context(|| format!("cannot list {}", dir.display()))
}
