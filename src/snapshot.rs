use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use anyhow::{Result, bail};

use crate::id::Id;
use crate::object::{Entry, FileRef, Kind, Tree};
use crate::repo::Repo;
use crate::store::Store;

/// A file as a version holds it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Leaf {
    pub content: FileRef,
    pub exec: bool,
}

/// Every file of a version, keyed by its path with `/` between components.
pub type Snapshot = BTreeMap<String, Leaf>;

/// Every file a tree holds. A tree from a remote is checked as it is read: one whose paths nest
/// too deep, that holds more entries than any version could, or that names a path as both a
/// file and a directory is refused before anything acts on it.
pub fn flatten(repo: &Repo, tree: &Id) -> Result<Snapshot> {
    flatten_below(repo, tree, "")
}

/// Every file `tree` holds, with `prefix` and a `/` before each path when it is not empty.
fn flatten_below(repo: &Repo, tree: &Id, prefix: &str) -> Result<Snapshot> {
    let mut walk = Walk {
        repo,
        trees: HashMap::new(),
        entries: 0,
        path_bytes: 0,
        out: Snapshot::new(),
    };
    walk.collect(tree, prefix)?;
    check_paths(&walk.out)?;
    Ok(walk.out)
}

/// The files at or under `path` in `tree`, keyed by their full paths, reading only the trees on
/// the way there and below it; `""` is the whole tree. `None` when `tree` holds no such path.
pub fn flatten_at(repo: &Repo, tree: &Id, path: &str) -> Result<Option<Snapshot>> {
    if path.is_empty() {
        return flatten(repo, tree).map(Some);
    }
    let Some(entry) = entry_at(repo, tree, path)? else {
        return Ok(None);
    };
    if entry.content.kind == Kind::Tree {
        return flatten_below(repo, &entry.content.id, path).map(Some);
    }
    let leaf = Leaf {
        content: entry.content,
        exec: entry.exec,
    };
    Ok(Some(Snapshot::from([(path.to_owned(), leaf)])))
}

/// The file at `path` in `tree`, reading only the trees on the way to it.
pub fn find(repo: &Repo, tree: &Id, path: &str) -> Result<Option<FileRef>> {
    Ok(entry_at(repo, tree, path)?
        .map(|entry| entry.content)
        .filter(|content| content.kind != Kind::Tree))
}

/// The entry `path` names in `tree`, a file or a directory.
fn entry_at(repo: &Repo, tree: &Id, path: &str) -> Result<Option<Entry>> {
    let mut tree = *tree;
    let mut names = path.split('/').peekable();
    while let Some(name) = names.next() {
        let entries = repo.tree(&tree)?.entries;
        let Some(entry) = entries.into_iter().find(|e| e.name == name) else {
            return Ok(None);
        };
        match (names.peek(), entry.content.kind) {
            (None, _) => return Ok(Some(entry)),
            (Some(_), Kind::Tree) => tree = entry.content.id,
            _ => return Ok(None),
        }
    }
    Ok(None)
}

/// The longest path a version may hold, in bytes; it also bounds how deep trees can nest.
const MAX_PATH: usize = 4096;

/// The most files a version may hold. Trees that share subtrees could otherwise describe more
/// than memory holds, or more than a checkout could walk, in a few kilobytes, so every entry a
/// walk meets, directories included, counts against twice this, and all paths together against
/// a gibibyte.
pub const MAX_FILES: usize = 10_000_000;
const MAX_ENTRIES: usize = 2 * MAX_FILES;
const MAX_PATH_BYTES: usize = 1 << 30;

/// Refuses a snapshot that names a path as both a file and a directory, which no disk can hold.
pub fn check_paths(snapshot: &Snapshot) -> Result<()> {
    for path in snapshot.keys() {
        let inside = format!("{path}/");
        if snapshot
            .range(inside.clone()..)
            .next()
            .is_some_and(|(next, _)| next.starts_with(&inside))
        {
            bail!("{path:?} is both a file and a directory");
        }
    }
    Ok(())
}

/// A walk over the trees of one version. A tree met twice is read once.
struct Walk<'a> {
    repo: &'a Repo,
    trees: HashMap<Id, Rc<Tree>>,
    entries: usize,
    path_bytes: usize,
    out: Snapshot,
}

impl Walk<'_> {
    fn collect(&mut self, tree: &Id, prefix: &str) -> Result<()> {
        if prefix.len() > MAX_PATH {
            bail!("a path in this version is longer than {MAX_PATH} bytes");
        }
        let tree = match self.trees.get(tree) {
            Some(read) => Rc::clone(read),
            None => {
                let read = Rc::new(self.repo.tree(tree)?);
                self.trees.insert(*tree, Rc::clone(&read));
                read
            }
        };
        for entry in &tree.entries {
            self.entries += 1;
            self.path_bytes += prefix.len() + 1 + entry.name.len();
            if self.entries > MAX_ENTRIES || self.path_bytes > MAX_PATH_BYTES {
                bail!("this version holds more files than baros can check out");
            }
            let path = if prefix.is_empty() {
                entry.name.clone()
            } else {
                format!("{prefix}/{}", entry.name)
            };
            match entry.content.kind {
                Kind::Tree => self.collect(&entry.content.id, &path)?,
                _ => {
                    self.out.insert(
                        path,
                        Leaf {
                            content: entry.content,
                            exec: entry.exec,
                        },
                    );
                }
            }
        }
        Ok(())
    }
}

/// Stores the trees that hold `snapshot` and returns the root. Unchanged directories hash to
/// the trees already stored, so only the path from each changed file to the root is new.
pub fn write_tree(store: &Store, snapshot: &Snapshot) -> Result<Id> {
    let files: Vec<(&str, Leaf)> = snapshot
        .iter()
        .map(|(path, leaf)| (path.as_str(), *leaf))
        .collect();
    Ok(build(&files, &|bytes| store.write(bytes))?.id)
}

/// The id [`write_tree`] gives files listed in path order, worked out without storing anything.
pub fn tree_id(files: &[(&str, Leaf)]) -> Result<Id> {
    Ok(build(files, &|bytes| Ok(Id::of(bytes)))?.id)
}

fn build(files: &[(&str, Leaf)], save: &dyn Fn(&[u8]) -> Result<Id>) -> Result<FileRef> {
    let mut entries = Vec::new();
    let mut i = 0;
    while i < files.len() {
        let (path, leaf) = files[i];
        let Some((dir, _)) = path.split_once('/') else {
            entries.push(Entry {
                name: path.to_owned(),
                exec: leaf.exec,
                content: leaf.content,
            });
            i += 1;
            continue;
        };
        let inside =
            |p: &str| p.len() > dir.len() && p.starts_with(dir) && p.as_bytes()[dir.len()] == b'/';
        let end = i + files[i..].iter().take_while(|(p, _)| inside(p)).count();
        let children: Vec<(&str, Leaf)> = files[i..end]
            .iter()
            .map(|&(p, l)| (&p[dir.len() + 1..], l))
            .collect();
        entries.push(Entry {
            name: dir.to_owned(),
            exec: false,
            content: build(&children, save)?,
        });
        i = end;
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(pair) = entries.windows(2).find(|pair| pair[0].name == pair[1].name) {
        bail!("{:?} is both a file and a directory", pair[0].name);
    }
    let size = entries.iter().map(|e| e.content.size).sum();
    let id = save(&Tree { entries }.encode())?;
    Ok(FileRef {
        kind: Kind::Tree,
        id,
        size,
    })
}

#[cfg(test)]
mod tests {
    use proptest::collection::{btree_set, vec};
    use proptest::prelude::*;

    use super::*;

    /// Paths over names that sort on either side of `/`, as `a-b` and `a.b` do around `a/`.
    fn path() -> impl Strategy<Value = String> {
        let name = prop_oneof![Just("a"), Just("b"), Just("a-b"), Just("a.b")];
        vec(name, 1..4).prop_map(|names| names.join("/"))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn flatten_at_gives_the_files_at_or_under_a_path(
            paths in btree_set(path(), 1..24),
            spec in prop_oneof![Just(String::new()), path()],
            exec: bool,
        ) {
            let snapshot: Snapshot = paths
                .iter()
                .filter(|p| !paths.iter().any(|q| q.starts_with(&format!("{p}/"))))
                .map(|p| {
                    let content = FileRef { kind: Kind::Blob, id: Id::of(p.as_bytes()), size: 1 };
                    (p.clone(), Leaf { content, exec })
                })
                .collect();
            let dir = tempfile::tempdir().unwrap();
            let repo = Repo::init(dir.path()).unwrap();
            let root = write_tree(&repo.store, &snapshot).unwrap();
            let under: Snapshot = snapshot
                .iter()
                .filter(|(p, _)| {
                    spec.is_empty() || **p == spec || p.starts_with(&format!("{spec}/"))
                })
                .map(|(p, leaf)| (p.clone(), *leaf))
                .collect();
            let found = flatten_at(&repo, &root, &spec).unwrap();
            prop_assert_eq!(found, (!under.is_empty()).then_some(under));
        }
    }

    #[test]
    fn nested_paths_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let leaf = |bytes: &[u8]| Leaf {
            content: FileRef {
                kind: Kind::Blob,
                id: repo.store.write(bytes).unwrap(),
                size: bytes.len() as u64,
            },
            exec: false,
        };
        let snapshot: Snapshot = [
            ("data.txt", leaf(b"1")),
            ("data/train/shard-0.jsonl", leaf(b"2")),
            ("data/val.jsonl", leaf(b"3")),
            ("data-v2/x", leaf(b"4")),
            ("train.py", leaf(b"5")),
        ]
        .into_iter()
        .map(|(p, l)| (p.to_owned(), l))
        .collect();
        let root = write_tree(&repo.store, &snapshot).unwrap();
        assert_eq!(flatten(&repo, &root).unwrap(), snapshot);
        let files: Vec<(&str, Leaf)> = snapshot.iter().map(|(p, l)| (p.as_str(), *l)).collect();
        assert_eq!(tree_id(&files).unwrap(), root);
        assert_eq!(
            repo.tree(&root)
                .unwrap()
                .entries
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            ["data", "data-v2", "data.txt", "train.py"]
        );
    }
}
