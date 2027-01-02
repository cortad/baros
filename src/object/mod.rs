//! The text formats of structured objects. Chunks are raw bytes; everything else is UTF-8 that
//! starts with a line naming its kind. Objects can arrive from a shared remote, so decoding
//! checks every field and refuses anything it did not write itself.

use std::collections::HashMap;
use std::fmt::Write;

use anyhow::{Context, Result, bail};

use crate::chunk;
use crate::id::Id;

mod check;
mod run;

pub use check::{check_metric_name, check_name, check_run_id, check_text};
pub use run::{Outcome, Run};

/// The largest object baros writes, with room to spare: chunks stop at 4 MiB and a chunk list
/// takes about 76 bytes per MiB of its file. Anything larger from a remote is refused.
pub const MAX_OBJECT: u64 = 64 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A file whose content is a single chunk.
    Blob,
    /// A file whose content is the chunks of a list, in order.
    List,
    Tree,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Blob => "blob",
            Kind::List => "list",
            Kind::Tree => "tree",
        }
    }

    pub fn parse(s: &str) -> Result<Kind> {
        Ok(match s {
            "blob" => Kind::Blob,
            "list" => Kind::List,
            "tree" => Kind::Tree,
            _ => bail!("unknown entry kind {s:?}"),
        })
    }
}

/// Where a file's bytes live and how many there are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FileRef {
    pub kind: Kind,
    pub id: Id,
    pub size: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub name: String,
    pub exec: bool,
    pub content: FileRef,
}

#[derive(Default, Clone, PartialEq, Eq, Debug)]
pub struct Tree {
    pub entries: Vec<Entry>,
}

impl Tree {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = String::from("tree\n");
        for e in &self.entries {
            let flag = if e.exec { 'x' } else { '-' };
            let c = &e.content;
            writeln!(
                out,
                "{flag} {} {} {} {}",
                c.kind.as_str(),
                c.id,
                c.size,
                e.name
            )
            .unwrap();
        }
        out.into_bytes()
    }

    pub fn decode(bytes: &[u8]) -> Result<Tree> {
        let mut lines = body(bytes, "tree")?;
        let mut entries: Vec<Entry> = Vec::new();
        for line in lines.by_ref() {
            let mut fields = line.splitn(5, ' ');
            let (Some(flag), Some(kind), Some(id), Some(size), Some(name)) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                bail!("malformed tree entry {line:?}");
            };
            check_name(name)?;
            if entries
                .last()
                .is_some_and(|last| last.name.as_str() >= name)
            {
                bail!("tree entries are not sorted at {name:?}");
            }
            let exec = match flag {
                "x" => true,
                "-" => false,
                _ => bail!("malformed tree entry {line:?}"),
            };
            entries.push(Entry {
                name: name.to_owned(),
                exec,
                content: FileRef {
                    kind: Kind::parse(kind)?,
                    id: parse_id(id)?,
                    size: size.parse()?,
                },
            });
        }
        canonical(bytes, Tree { entries }, Tree::encode, "tree")
    }
}

/// The most times one chunk may appear in a list. A real file repeats a chunk where it holds one
/// value over and over, such as zeroed optimizer state. The chunker cuts a single repeated byte
/// at [`chunk::MAX_SIZE`], so this allows 256 GiB of it in a file, but a longer repeated pattern
/// can cut near [`chunk::MIN_SIZE`], which brings the cap down to about 16 GiB. Past it, a list
/// costs a remote a few bytes per entry while a checkout writes a whole chunk for each.
///
/// The cap counts each chunk on its own, so a list of a few distinct chunks, each repeated up to
/// the cap, still names terabytes. The bound on what a checkout writes is the free space check
/// in `worktree::checkout`, not this.
pub const MAX_REPEATS: usize = 1 << 16;

/// The chunks of one file and their lengths, in order.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct List {
    pub chunks: Vec<(Id, u64)>,
}

impl List {
    /// Refuses a list that names one chunk more than [`MAX_REPEATS`] times.
    pub fn check_repeats(&self) -> Result<()> {
        let mut seen: HashMap<&Id, usize> = HashMap::with_capacity(self.chunks.len());
        for (id, _) in &self.chunks {
            let count = seen.entry(id).or_default();
            *count += 1;
            if *count > MAX_REPEATS {
                bail!(
                    "the list names chunk {} more than {MAX_REPEATS} times",
                    id.short()
                );
            }
        }
        Ok(())
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = String::with_capacity(6 + self.chunks.len() * 76);
        out.push_str("list\n");
        for (id, len) in &self.chunks {
            writeln!(out, "{id} {len}").unwrap();
        }
        out.into_bytes()
    }

    /// Reads a list, refusing a chunk length no chunker makes, none empty and none longer than
    /// [`chunk::MAX_SIZE`], and a chunk repeated more than [`MAX_REPEATS`] times.
    pub fn decode(bytes: &[u8]) -> Result<List> {
        let chunks = body(bytes, "list")?
            .map(|line| {
                let (id, len) = line.split_once(' ').context("malformed list entry")?;
                let len: u64 = len.parse()?;
                if len == 0 || len > chunk::MAX_SIZE as u64 {
                    bail!("a list entry gives a chunk of {len} bytes");
                }
                Ok((parse_id(id)?, len))
            })
            .collect::<Result<_>>()?;
        let list = canonical(bytes, List { chunks }, List::encode, "list")?;
        list.check_repeats()?;
        Ok(list)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Signature {
    pub name: String,
    pub email: String,
    /// Seconds since the Unix epoch.
    pub time: i64,
}

impl Signature {
    fn encode(&self) -> String {
        format!("{} <{}> {}", self.name, self.email, self.time)
    }

    fn decode(s: &str) -> Result<Signature> {
        let (who, time) = s.rsplit_once(' ').context("malformed signature")?;
        let (name, email) = who
            .strip_suffix('>')
            .and_then(|w| w.rsplit_once(" <"))
            .context("malformed signature")?;
        check_text(name, false)?;
        check_text(email, false)?;
        Ok(Signature {
            name: name.to_owned(),
            email: email.to_owned(),
            time: time.parse()?,
        })
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Commit {
    pub tree: Id,
    pub parents: Vec<Id>,
    pub author: Signature,
    pub message: String,
}

impl Commit {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = format!("commit\ntree {}\n", self.tree);
        for parent in &self.parents {
            writeln!(out, "parent {parent}").unwrap();
        }
        writeln!(out, "author {}\n\n{}", self.author.encode(), self.message).unwrap();
        out.into_bytes()
    }

    pub fn decode(bytes: &[u8]) -> Result<Commit> {
        let (headers, message) = split_message(bytes, "commit")?;
        let (mut tree, mut parents, mut author) = (None, Vec::new(), None);
        for (key, value) in headers {
            match key {
                "tree" => tree = Some(parse_id(value)?),
                "parent" => parents.push(parse_id(value)?),
                "author" => author = Some(Signature::decode(value)?),
                _ => bail!("unknown commit field {key:?}"),
            }
        }
        check_text(&message, true)?;
        let commit = Commit {
            tree: tree.context("commit has no tree")?,
            parents,
            author: author.context("commit has no author")?,
            message,
        };
        canonical(bytes, commit, Commit::encode, "commit")
    }
}

fn parse_id(s: &str) -> Result<Id> {
    Id::parse(s).with_context(|| format!("malformed object id {s:?}"))
}

fn parse_file_ref(s: &str) -> Result<FileRef> {
    let mut f = s.split(' ');
    let (Some(kind), Some(id), Some(size), None) = (f.next(), f.next(), f.next(), f.next()) else {
        bail!("malformed file reference {s:?}");
    };
    Ok(FileRef {
        kind: Kind::parse(kind)?,
        id: parse_id(id)?,
        size: size.parse()?,
    })
}

/// What follows the line naming an object's kind.
fn after_kind<'a>(bytes: &'a [u8], kind: &str) -> Result<&'a str> {
    let text = std::str::from_utf8(bytes).with_context(|| format!("{kind} object is not UTF-8"))?;
    text.strip_prefix(kind)
        .and_then(|r| r.strip_prefix('\n'))
        .with_context(|| format!("not a {kind} object"))
}

/// Refuses an object that decodes but is not byte for byte what encoding it gives back, so that
/// one object never has two ids: the parsers alone would take `\r\n` line ends, a missing last
/// line break or a size written as `+1`.
fn canonical<T>(bytes: &[u8], decoded: T, encode: fn(&T) -> Vec<u8>, kind: &str) -> Result<T> {
    if encode(&decoded) != bytes {
        bail!("the {kind} is not written the way baros writes one");
    }
    Ok(decoded)
}

fn body<'a>(bytes: &'a [u8], kind: &str) -> Result<impl Iterator<Item = &'a str>> {
    Ok(after_kind(bytes, kind)?.lines())
}

fn split_message<'a>(bytes: &'a [u8], kind: &str) -> Result<(Vec<(&'a str, &'a str)>, String)> {
    let (headers, message) = after_kind(bytes, kind)?
        .split_once("\n\n")
        .with_context(|| format!("{kind} object has no message"))?;
    let headers = headers
        .lines()
        .map(|line| {
            line.split_once(' ')
                .with_context(|| format!("malformed {kind} field {line:?}"))
        })
        .collect::<Result<_>>()?;
    Ok((
        headers,
        message.strip_suffix('\n').unwrap_or(message).to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn signature() -> Signature {
        Signature {
            name: "Ana Diaz".into(),
            email: "ana@example.com".into(),
            time: 1_767_225_600,
        }
    }

    #[test]
    fn only_the_way_baros_writes_an_object_decodes() {
        let id = Id::of(b"weights");
        let tree = format!("tree\n- blob {id} 1 a\n");
        assert!(Tree::decode(tree.as_bytes()).is_ok());
        for other in [
            format!("tree\r\n- blob {id} 1 a\r\n"),
            format!("tree\n- blob {id} 1 a"),
            format!("tree\n- blob {id} +1 a\n"),
            format!("tree\n- blob {id} 01 a\n"),
        ] {
            assert!(Tree::decode(other.as_bytes()).is_err(), "{other:?}");
        }
        assert!(List::decode(format!("list\n{id} 01\n").as_bytes()).is_err());
        let commit = format!("commit\ntree {id}\nauthor Ana <a@b> +5\n\nmessage\n");
        assert!(Commit::decode(commit.as_bytes()).is_err());
    }

    #[test]
    fn lists_refuse_chunk_lengths_no_chunker_makes() {
        let id = Id::of(b"chunk");
        for len in [0, chunk::MAX_SIZE as u64 + 1, u64::MAX] {
            let list = format!("list\n{id} {len}\n");
            assert!(List::decode(list.as_bytes()).is_err(), "{len}");
        }
        let list = format!("list\n{id} {}\n", chunk::MAX_SIZE);
        assert_eq!(List::decode(list.as_bytes()).unwrap().chunks.len(), 1);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tens of thousands of entries take minutes under Miri")]
    fn lists_refuse_a_chunk_repeated_past_the_cap() {
        let (id, other) = (Id::of(b"zeros"), Id::of(b"weights"));
        let list = |repeats| {
            let mut chunks = vec![(id, 4); repeats];
            chunks.insert(1, (other, 4));
            List { chunks }.encode()
        };
        assert!(List::decode(&list(MAX_REPEATS)).is_ok());
        let refused = List::decode(&list(MAX_REPEATS + 1)).unwrap_err();
        assert!(refused.to_string().contains(&id.short()), "{refused}");
    }

    #[test]
    fn tree_round_trip_and_validation() {
        let file = |kind, size| FileRef {
            kind,
            id: Id::of(b"x"),
            size,
        };
        let tree = Tree {
            entries: vec![
                Entry {
                    name: "model weights.safetensors".into(),
                    exec: false,
                    content: file(Kind::List, 9_000_000),
                },
                Entry {
                    name: "train.sh".into(),
                    exec: true,
                    content: file(Kind::Blob, 120),
                },
            ],
        };
        assert_eq!(Tree::decode(&tree.encode()).unwrap(), tree);

        for hostile in [
            "../../etc/passwd",
            "..",
            ".git",
            ".GIT",
            ".Baros",
            ".g\u{200c}it",
            ".git. ",
            ".baro\u{17f}",
        ] {
            let text = format!("tree\n- blob {} 1 {hostile}\n", Id::of(b"x"));
            assert!(Tree::decode(text.as_bytes()).is_err(), "{hostile:?}");
        }
        let unsorted = format!(
            "tree\n- blob {id} 1 b\n- blob {id} 1 a\n",
            id = Id::of(b"x")
        );
        assert!(Tree::decode(unsorted.as_bytes()).is_err());
    }

    #[test]
    fn commit_round_trip_keeps_multiline_messages() {
        let commit = Commit {
            tree: Id::of(b"tree"),
            parents: vec![Id::of(b"a"), Id::of(b"b")],
            author: signature(),
            message: "Warm up for 500 steps\n\nLoss spikes at step 40 are gone.".into(),
        };
        assert_eq!(Commit::decode(&commit.encode()).unwrap(), commit);
    }
}
