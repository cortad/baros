use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Seek, Write as _};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::fs::temp_file;
use crate::id::Id;
use crate::object::{FileRef, Kind};
use crate::repo::Repo;
use crate::snapshot::{Leaf, Snapshot};

const HEADER: &str = "baros index 1";

/// What the file looked like when it was hashed. If it still looks the same, it is the same.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stat {
    pub size: u64,
    pub mtime: i64,
    pub ctime: i64,
    pub ino: u64,
}

impl Stat {
    pub fn of(meta: &Metadata) -> Stat {
        Stat {
            size: meta.len(),
            mtime: meta.mtime() * 1_000_000_000 + meta.mtime_nsec(),
            ctime: meta.ctime() * 1_000_000_000 + meta.ctime_nsec(),
            ino: meta.ino(),
        }
    }
}

pub fn is_exec(meta: &Metadata) -> bool {
    meta.permissions().mode() & 0o111 != 0
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub leaf: Leaf,
    pub stat: Stat,
}

/// The staging area: the files the next commit will hold, each with the stat data it had when
/// it was hashed, so that `status` and `add` skip every file that has not changed since.
pub struct Index {
    pub entries: BTreeMap<String, Entry>,
    /// The index file's own mtime when it was read. A file modified in the same instant the index
    /// was written can keep its stat data while its bytes change, so it is trusted only when it
    /// is older than the index ("racy git").
    written: i64,
}

impl Index {
    pub fn load(repo: &Repo) -> Result<Index> {
        Index::load_in(&repo.dir)
    }

    /// The index of the working tree whose HEAD and index are in `dir`.
    pub fn load_in(dir: &Path) -> Result<Index> {
        let mut file = match File::open(dir.join("index")) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Index {
                    entries: BTreeMap::new(),
                    written: 0,
                });
            }
            Err(e) => return Err(e).context("cannot read the index"),
        };
        let meta = file.metadata().context("cannot read the index")?;
        let mut text = String::new();
        file.read_to_string(&mut text)
            .context("cannot read the index")?;
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            bail!(
                "the index was written by another version of baros; remove .baros/index and stage the files again with `baros add .`"
            );
        }
        let entries = lines
            .map(parse_entry)
            .collect::<Result<_>>()
            .context("the index is corrupt; remove .baros/index and stage the files again with `baros add .`")?;
        Ok(Index {
            entries,
            written: Stat::of(&meta).mtime,
        })
    }

    /// Writes the index. Callers hold [`Repo::lock`] and loaded the entries under it. A file that
    /// changed in the same instant the index is written looks unchanged to its stat data later,
    /// so such entries are written with a modification time that never matches and are hashed
    /// again next time, the way git smudges racily clean entries.
    pub fn save(&self, repo: &Repo) -> Result<()> {
        repo.store.persist()?;
        let (mut file, tmp) = temp_file(&repo.dir).context("cannot write the index")?;
        let written = (|| -> io::Result<()> {
            file.write_all(self.encode(i64::MAX).as_bytes())?;
            let now = Stat::of(&file.metadata()?).mtime;
            if self.entries.values().any(|e| e.stat.mtime >= now) {
                file.set_len(0)?;
                file.rewind()?;
                file.write_all(self.encode(now).as_bytes())?;
            }
            file.sync_all()?;
            fs::rename(&tmp, repo.dir.join("index"))?;
            File::open(&repo.dir)?.sync_all()
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written.context("cannot write the index")
    }

    fn encode(&self, racy_from: i64) -> String {
        let mut out = String::with_capacity(64 + self.entries.len() * 128);
        out.push_str(HEADER);
        out.push('\n');
        for (path, e) in &self.entries {
            let (c, s) = (&e.leaf.content, &e.stat);
            let flag = if e.leaf.exec { 'x' } else { '-' };
            let kind = c.kind.as_str();
            let mtime = if s.mtime >= racy_from { 0 } else { s.mtime };
            writeln!(
                out,
                "{flag} {kind} {} {} {mtime} {} {} {path}",
                c.id, c.size, s.ctime, s.ino
            )
            .unwrap();
        }
        out
    }

    /// Whether the file behind `entry` can be taken as unchanged without reading it.
    pub fn is_fresh(&self, entry: &Entry, stat: &Stat) -> bool {
        entry.stat == *stat && stat.mtime < self.written
    }

    pub fn snapshot(&self) -> Snapshot {
        self.entries
            .iter()
            .map(|(path, e)| (path.clone(), e.leaf))
            .collect()
    }
}

fn parse_entry(line: &str) -> Result<(String, Entry)> {
    let fields: Vec<&str> = line.splitn(8, ' ').collect();
    let &[flag, kind, id, size, mtime, ctime, ino, path] = &fields[..] else {
        bail!("malformed index line {line:?}");
    };
    let kind = match Kind::parse(kind)? {
        Kind::Tree => bail!("malformed index line {line:?}"),
        kind => kind,
    };
    let content = FileRef {
        kind,
        id: Id::parse(id).context("malformed id")?,
        size: size.parse()?,
    };
    let stat = Stat {
        size: content.size,
        mtime: mtime.parse()?,
        ctime: ctime.parse()?,
        ino: ino.parse()?,
    };
    Ok((
        path.to_owned(),
        Entry {
            leaf: Leaf {
                content,
                exec: flag == "x",
            },
            stat,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_as_new_as_the_index_are_hashed_again() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let leaf = Leaf {
            content: FileRef {
                kind: Kind::Blob,
                id: Id::of(b"w"),
                size: 1,
            },
            exec: false,
        };
        let stat = |mtime| Stat {
            size: 1,
            mtime,
            ctime: 1,
            ino: 7,
        };
        let mut index = Index {
            entries: BTreeMap::new(),
            written: 0,
        };
        index.entries.insert(
            "old".into(),
            Entry {
                leaf,
                stat: stat(1),
            },
        );
        index.entries.insert(
            "racy".into(),
            Entry {
                leaf,
                stat: stat(i64::MAX - 1),
            },
        );
        index.save(&repo).unwrap();
        let loaded = Index::load(&repo).unwrap();
        assert_eq!(loaded.entries["old"].stat.mtime, 1);
        assert_eq!(loaded.entries["racy"].stat.mtime, 0);
        assert!(loaded.is_fresh(&loaded.entries["old"], &stat(1)));
        assert!(!loaded.is_fresh(&loaded.entries["racy"], &stat(i64::MAX - 1)));
    }
}
