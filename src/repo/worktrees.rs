//! Working trees that share one repository. Each has its own HEAD, index and lock on its files;
//! all of them share the objects, refs, runs and configuration, so that several people or agents
//! can each work on a branch of their own at the same time.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::{DIR, Head, Repo, read_head};
use crate::fs::write_atomic_in;
use crate::lock::Lock;
use crate::output::clean;
use crate::store::Store;

const WORKTREES: &str = "worktrees";

pub struct Worktree {
    pub root: PathBuf,
    /// Its HEAD, index and lock: the repository itself for the main working tree.
    pub dir: PathBuf,
    pub head: Head,
}

impl Worktree {
    /// Why `branch` cannot be checked out in another working tree while this one has it.
    pub fn refusal(&self, branch: &str) -> String {
        let root = self.root.display();
        if self.root.exists() {
            format!(
                "{branch} is checked out in {root}; a branch can be checked out in one working tree at a time"
            )
        } else {
            format!(
                "{branch} is checked out in {root}, which is not there any more. If that working tree was moved, run any baros command in it and it records where it is now; if it was deleted, `baros worktree remove {root}` releases {branch}"
            )
        }
    }
}

impl Repo {
    /// Every working tree of the repository: the main one first, then the added ones by name.
    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        let main = Worktree {
            root: self
                .common
                .parent()
                .context("the repository has no working tree")?
                .to_owned(),
            dir: self.common.clone(),
            head: read_head(&self.common)?,
        };
        let entries = match fs::read_dir(self.common.join(WORKTREES)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![main]),
            Err(e) => return Err(e).context("cannot list the working trees"),
        };
        let mut added = Vec::new();
        for entry in entries {
            let dir = entry?.path();
            // An interrupted `worktree add` can leave a directory without HEAD, holding nothing.
            if !dir.join("HEAD").is_file() {
                continue;
            }
            let root = read_path(&dir.join("root"))?;
            let head = read_head(&dir)?;
            added.push(Worktree { root, dir, head });
        }
        added.sort_by(|a, b| a.dir.cmp(&b.dir));
        Ok([main].into_iter().chain(added).collect())
    }

    /// The working tree that has `branch` checked out, this one included.
    pub fn holder(&self, branch: &str) -> Result<Option<Worktree>> {
        let wanted = Head::Branch(branch.to_owned());
        Ok(self.worktrees()?.into_iter().find(|w| w.head == wanted))
    }

    /// Makes the empty directory `root` a working tree of this repository with HEAD at `head`,
    /// leaving its files for a checkout to write. Callers hold [`Repo::lock`], so that no other
    /// working tree takes the same branch or directory meanwhile. The marker is created only
    /// if none is there, so an add from another repository cannot take the directory over.
    pub fn add_worktree(&self, root: &Path, head: &Head) -> Result<Repo> {
        let dir = self.claim_dir(root)?;
        let added = Repo {
            root: root.to_owned(),
            dir,
            common: self.common.clone(),
            store: Store::new(self.common.join("objects")),
        };
        let made = write_atomic_in(&added.dir.join("root"), &line(root), true)
            .map_err(anyhow::Error::from)
            .and_then(|()| added.set_head(head))
            .and_then(|()| create_marker(root, &added.dir));
        if made.is_err() {
            let _ = fs::remove_dir_all(&added.dir);
        }
        made.map(|()| added)
    }

    /// Creates the directory for a new working tree's HEAD and index, named after its root and
    /// numbered when that name is taken.
    fn claim_dir(&self, root: &Path) -> Result<PathBuf> {
        let parent = self.common.join(WORKTREES);
        fs::create_dir_all(&parent).context("cannot record the working tree")?;
        let name: String = root
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "_-".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let name = if name.is_empty() {
            "tree".to_owned()
        } else {
            name
        };
        let mut n = 1;
        loop {
            let dir = match n {
                1 => parent.join(&name),
                _ => parent.join(format!("{name}-{n}")),
            };
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(dir),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
                Err(e) => return Err(e).context("cannot record the working tree"),
            }
        }
    }
}

/// Writes the `.baros` file that makes `root` a working tree of the repository `dir` belongs to,
/// failing if the directory already has one.
fn create_marker(root: &Path, dir: &Path) -> Result<()> {
    let path = root.join(DIR);
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("cannot create {}", path.display()))?;
    file.write_all(&line(dir))?;
    file.sync_all()?;
    File::open(root)?.sync_all()?;
    Ok(())
}

/// Opens a working tree made with `baros worktree add`, whose `.baros` is a file naming its own
/// directory inside the repository it shares. A working tree that was moved records where it
/// is now, so that the others stop taking it for gone. A copy is refused while the original is
/// still there: both would drive one HEAD and index, and each commit would undo the other's.
pub(super) fn open(root: &Path, marker: &Path) -> Result<Repo> {
    let dir = read_path(marker)?;
    let common = dir
        .parent()
        .filter(|p| p.file_name() == Some(OsStr::new(WORKTREES)))
        .and_then(Path::parent)
        .filter(|common| common.join("HEAD").is_file() && dir.join("HEAD").is_file())
        .with_context(|| {
            format!(
                "{} is a working tree of a repository that was moved or deleted: {}",
                root.display(),
                dir.display()
            )
        })?
        .to_owned();
    let recorded = read_path(&dir.join("root"))?;
    if recorded != root {
        let _lock = Lock::acquire(&common.join("lock"))?;
        if claims(&recorded, &dir) && !same_dir(&recorded, root) {
            bail!(
                "{} is a copy of the working tree at {}, and both would share one HEAD and \
                 index; make another working tree with `baros worktree add`, or delete one of them",
                clean(&root.to_string_lossy()),
                clean(&recorded.to_string_lossy())
            );
        }
        write_atomic_in(&dir.join("root"), &line(root), true)?;
    }
    Ok(Repo {
        root: root.to_owned(),
        store: Store::new(common.join("objects")),
        dir,
        common,
    })
}

/// Whether `root` still holds a `.baros` file naming `dir`.
fn claims(root: &Path, dir: &Path) -> bool {
    let marker = root.join(DIR);
    marker.is_file() && read_path(&marker).is_ok_and(|named| named == dir)
}

/// Whether two paths reach one directory, as a bind mount or a renamed parent can make them.
fn same_dir(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

fn line(path: &Path) -> Vec<u8> {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(b'\n');
    bytes
}

fn read_path(file: &Path) -> Result<PathBuf> {
    let bytes = fs::read(file).with_context(|| format!("cannot read {}", file.display()))?;
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    Ok(PathBuf::from(OsStr::from_bytes(bytes)))
}
