use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

mod refs;
mod resolve;
mod worktrees;

pub use refs::{check_ref_name, clashes};

use crate::config::Config;
use crate::fs::write_atomic_in;
use crate::id::Id;
use crate::lock::Lock;
use crate::object::{Commit, List, Run, Signature, Tree, check_run_id};
use crate::output::clean;
use crate::store::Store;

pub const DIR: &str = ".baros";

pub struct Repo {
    /// The working tree.
    pub root: PathBuf,
    /// What belongs to this working tree alone: its HEAD, its index and the lock on its files.
    /// This is `.baros` in the main working tree, and `.baros/worktrees/<name>` for one made
    /// with `baros worktree add`.
    pub dir: PathBuf,
    /// What all working trees share: objects, refs, runs and the configuration.
    pub common: PathBuf,
    pub store: Store,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Head {
    Branch(String),
    Detached(Id),
}

impl Repo {
    /// Creates a repository in `root`, or finishes one an interrupted `init` left without its
    /// HEAD. A `.baros` holding anything `init` does not make, such as a config, came from
    /// elsewhere and is left alone.
    pub fn init(root: &Path) -> Result<Repo> {
        let dir = root.join(DIR);
        if dir.join("HEAD").is_file() {
            bail!("{} already holds a baros repository", root.display());
        }
        if dir.is_file() {
            bail!(
                "{} is a working tree of another repository (see `baros worktree list`)",
                root.display()
            );
        }
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries {
                let name = entry?.file_name();
                if !matches!(name.to_str(), Some("objects" | "refs" | "runs")) {
                    bail!(
                        "{} holds a {DIR} that `baros init` did not make, with {} in it; remove it to start again",
                        root.display(),
                        name.to_string_lossy()
                    );
                }
            }
        }
        for sub in ["objects", "refs/heads", "refs/tags", "refs/runs", "runs"] {
            fs::create_dir_all(dir.join(sub))
                .with_context(|| format!("cannot create {}", dir.display()))?;
        }
        let repo = Repo::at(root.to_owned());
        repo.set_head(&Head::Branch("main".into()))?;
        Ok(repo)
    }

    /// Finds the repository that holds `start`, searching upwards like git does.
    pub fn discover(start: &Path) -> Result<Repo> {
        let start =
            fs::canonicalize(start).with_context(|| format!("cannot open {}", start.display()))?;
        let mut root = start.as_path();
        loop {
            let marker = root.join(DIR);
            if marker.join("HEAD").is_file() {
                check_owner(root, &marker)?;
                return Ok(Repo::at(root.to_owned()));
            }
            if marker.is_file() {
                check_owner(root, &marker)?;
                return worktrees::open(root, &marker);
            }
            root = match root.parent() {
                Some(parent) => parent,
                None => bail!("not inside a baros repository (run `baros init` to create one)"),
            };
        }
    }

    fn at(root: PathBuf) -> Repo {
        let dir = root.join(DIR);
        Repo {
            store: Store::new(dir.join("objects")),
            common: dir.clone(),
            dir,
            root,
        }
    }

    /// Serializes every change to refs, HEAD and the index. Writers hold it for milliseconds:
    /// hashing and storing objects happens before it is taken.
    pub fn lock(&self) -> Result<Lock> {
        Lock::acquire(&self.common.join("lock"))
    }

    /// Serializes the commands that read or write the files of the working tree as a whole, so
    /// that a checkout and an `add` never see each other half done. Hashing a large checkpoint
    /// takes minutes, so it waits for as long as the other command holds it. It is taken once
    /// per command, before [`Repo::lock`] and never while holding it.
    pub fn lock_worktree(&self) -> Result<Lock> {
        Lock::wait(&self.dir.join("worktree.lock"), || {
            let _ = writeln!(
                std::io::stderr(),
                "waiting for another baros command to finish with the working tree"
            );
        })
    }

    pub fn head(&self) -> Result<Head> {
        read_head(&self.dir)
    }

    pub fn set_head(&self, head: &Head) -> Result<()> {
        let text = match head {
            Head::Branch(branch) => format!("ref: refs/heads/{branch}\n"),
            Head::Detached(id) => format!("{id}\n"),
        };
        self.store.persist()?;
        write_atomic_in(&self.dir.join("HEAD"), text.as_bytes(), true).context("cannot update HEAD")
    }

    pub fn head_commit(&self) -> Result<Option<Id>> {
        match self.head()? {
            Head::Branch(branch) => self.read_ref(&format!("refs/heads/{branch}")),
            Head::Detached(id) => Ok(Some(id)),
        }
    }

    pub fn commit(&self, id: &Id) -> Result<Commit> {
        Commit::decode(&self.store.read(id)?)
            .with_context(|| format!("{} is not a commit", id.short()))
    }

    pub fn tree(&self, id: &Id) -> Result<Tree> {
        Tree::decode(&self.store.read(id)?).with_context(|| format!("{} is not a tree", id.short()))
    }

    pub fn list(&self, id: &Id) -> Result<List> {
        List::decode(&self.store.read(id)?)
            .with_context(|| format!("{} is not a chunk list", id.short()))
    }

    pub fn run(&self, name: &str) -> Result<Run> {
        check_run_id(name)?;
        let id = self
            .read_ref(&format!("refs/runs/{name}"))?
            .with_context(|| format!("no run named {name} (see `baros runs`)"))?;
        Run::decode(&self.store.read(&id)?).with_context(|| format!("run {name} is corrupt"))
    }

    pub fn config(&self) -> Result<Config> {
        Config::load(&self.common.join("config"))
    }

    /// Who is writing: `BAROS_AUTHOR_NAME` and `BAROS_AUTHOR_EMAIL`, then this repository's
    /// `user.name` and `user.email`, then git's, then the login name with no email, so nobody
    /// has to configure anything before a first commit. The login name is said on stderr when
    /// used, since nobody typed it and history keeps it for good.
    pub fn signature(&self) -> Result<Signature> {
        let config = self.config()?;
        let env = std::env::var("BAROS_AUTHOR_NAME").ok().map(|name| {
            (
                name,
                std::env::var("BAROS_AUTHOR_EMAIL").unwrap_or_default(),
            )
        });
        let own = || {
            config.get("user.name").map(|n| {
                (
                    n.to_owned(),
                    config.get("user.email").unwrap_or("").to_owned(),
                )
            })
        };
        let git =
            || git_config("user.name").map(|n| (n, git_config("user.email").unwrap_or_default()));
        let mut from_login = false;
        let login = || {
            from_login = true;
            ["USER", "LOGNAME"]
                .into_iter()
                .filter_map(|key| std::env::var(key).ok())
                .find(|name| !name.trim().is_empty())
                .map(|name| (name, String::new()))
        };
        let (name, email) = env
            .or_else(own)
            .or_else(git)
            .or_else(login)
            .filter(|(name, _)| !name.is_empty())
            .context("set your name with `baros config user.name \"Your Name\"`")?;
        if [&name, &email]
            .iter()
            .any(|v| v.contains(['<', '>']) || v.chars().any(char::is_control))
        {
            bail!("author names and emails cannot contain control characters or angle brackets");
        }
        if from_login {
            note_login_author(&name);
        }
        Ok(Signature {
            name,
            email,
            time: now_ms() / 1000,
        })
    }
}

/// Names working trees, separated by colons, that may be used although another user owns them.
pub const SAFE_ENV: &str = "BAROS_SAFE_DIRECTORIES";

/// Refuses a repository another user owns, unless [`SAFE_ENV`] names its working tree. On a
/// shared volume anyone can create `/scratch/.baros`, and discovery would otherwise store the
/// files of every directory below it in their repository and push them where they say.
fn check_owner(root: &Path, marker: &Path) -> Result<()> {
    let owner = fs::metadata(marker)
        .with_context(|| format!("cannot read {}", marker.display()))?
        .uid();
    // SAFETY: geteuid has no preconditions and cannot fail.
    if owner == unsafe { libc::geteuid() } || is_trusted(root) {
        return Ok(());
    }
    bail!(
        "{} belongs to another user (uid {owner}), so baros will not use it; if you trust \
         that user, add {} to {SAFE_ENV}",
        clean(&marker.to_string_lossy()),
        clean(&root.to_string_lossy())
    );
}

fn is_trusted(root: &Path) -> bool {
    std::env::var_os(SAFE_ENV).is_some_and(|list| {
        std::env::split_paths(&list)
            .filter(|path| path.is_absolute())
            .filter_map(|path| fs::canonicalize(path).ok())
            .any(|path| path == root)
    })
}

fn read_head(dir: &Path) -> Result<Head> {
    let text = fs::read_to_string(dir.join("HEAD")).context("cannot read HEAD")?;
    let text = text.trim_end();
    if let Some(branch) = text.strip_prefix("ref: refs/heads/") {
        return Ok(Head::Branch(branch.to_owned()));
    }
    Id::parse(text)
        .map(Head::Detached)
        .context("HEAD is corrupt")
}

/// Like git when it guesses an identity. Said once per command, since a merge or a run that
/// keeps outputs asks for the author more than once; a run says it before its command starts.
fn note_login_author(name: &str) {
    static NOTED: Once = Once::new();
    NOTED.call_once(|| {
        let _ = writeln!(
            std::io::stderr(),
            "recording the author as {name}, your login name, with no email; set yours with \
             `baros config user.name \"Your Name\"` and `baros config user.email you@example.com`"
        );
    });
}

fn git_config(key: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["config", "--get", key])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
