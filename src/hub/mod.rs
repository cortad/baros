//! `baros export`: the files of a version, or the outputs a run kept, sent to a model repository
//! on the Hugging Face Hub as one commit there, the way `huggingface-cli upload` sends them. The
//! Hub stores large files as LFS objects named by their SHA-256, so an object it already has is
//! not sent again, and an export that stopped can simply be repeated.
//!
//! The Hub is not a baros remote: it receives files, not baros's history or runs, and nothing is
//! fetched back from it.

mod client;
mod content;
pub mod target;
pub mod wire;

use std::collections::HashSet;
use std::io::Read;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::compare::all_runs;
use crate::edits::edits;
use crate::id::Id;
use crate::object::{FileRef, Run, check_name, check_run_id};
use crate::output::clean;
use crate::pool;
use crate::remote::{fill, shared_runs};
use crate::repo::Repo;
use crate::snapshot::{Snapshot, flatten};
use client::Hub;
use content::{Content, digest};
use target::{RepoId, check_revision};
use wire::{Action, Mode, Upload};

/// How many files are hashed, and LFS objects uploaded, at once.
const WORKERS: usize = 4;
/// The most file content one commit carries inline. The Hub asks for small text files inline
/// and everything large as LFS objects, so only an unusual repository comes near it.
const MAX_INLINE: u64 = 256 << 20;

/// What to export and where.
pub struct Export<'a> {
    /// A revision, or a run id for the outputs it kept.
    pub rev: &'a str,
    /// `hf://namespace/name`.
    pub to: &'a str,
    /// Only the files under this directory, placed at the top of the Hub repository.
    pub dir: Option<&'a str>,
    /// The Hub branch to commit to.
    pub revision: &'a str,
    /// Runs whose uncommitted edits may be sent.
    pub with_edits: &'a [String],
}

pub struct Exported {
    pub files: usize,
    pub bytes: u64,
    /// LFS objects sent, and their bytes.
    pub sent: usize,
    pub sent_bytes: u64,
    /// LFS objects the Hub had already.
    pub present: usize,
    /// Files the Hub repository's `.gitignore` leaves out.
    pub ignored: Vec<String>,
    pub commit: Option<String>,
}

pub fn export(repo: &Repo, export: &Export) -> Result<Exported> {
    let target = RepoId::parse(export.to)?;
    check_revision(export.revision)?;
    let shared = shared_runs(repo, export.with_edits)?;
    let source = choose(repo, export.rev)?;
    let (files, prefix) = under(source.files, export.dir)?;
    if files.is_empty() {
        match export.dir {
            Some(dir) => bail!("{} holds no files under {}", export.rev, clean(dir)),
            None => bail!("{} holds no files", export.rev),
        }
    }
    refuse_edits(repo, &files, &shared)?;
    let hub = Hub::open(target, export.revision)?;
    fill(repo, &files)?;
    let header = json!({
        "summary": summary(repo, &source.commit)?,
        "description": match &source.run {
            Some(run) => format!("Exported with baros from the outputs of run {run}, commit {}.", source.commit),
            None => format!("Exported with baros from commit {}.", source.commit),
        },
    });
    let named: Vec<(&str, FileRef)> = files
        .iter()
        .map(|(path, leaf)| (&path[prefix.len()..], leaf.content))
        .collect();
    send(repo, &hub, &named, header).map_err(|e| anyhow!(hub.scrub(&format!("{e:#}"))))
}

/// The files a version holds, or those a run's outputs add to what it ran on.
struct Source {
    files: Snapshot,
    commit: Id,
    run: Option<String>,
}

fn choose(repo: &Repo, rev: &str) -> Result<Source> {
    let is_run = check_run_id(rev).is_ok() && repo.read_ref(&format!("refs/runs/{rev}"))?.is_some();
    if !is_run {
        let commit = repo.resolve(rev)?;
        let files = flatten(repo, &repo.commit(&commit)?.tree)?;
        return Ok(Source {
            files,
            commit,
            run: None,
        });
    }
    let run = repo.run(rev)?;
    let output = run
        .output
        .with_context(|| format!("run {rev} kept no outputs"))?;
    let ran_on = flatten(repo, &run.snapshot)?;
    let files = flatten(repo, &repo.commit(&output)?.tree)?
        .into_iter()
        .filter(|(path, leaf)| ran_on.get(path).map(|l| l.content) != Some(leaf.content))
        .collect();
    Ok(Source {
        files,
        commit: output,
        run: Some(run.id),
    })
}

/// The files under `dir`, and the prefix that comes off their paths on the Hub.
fn under(files: Snapshot, dir: Option<&str>) -> Result<(Snapshot, String)> {
    let Some(dir) = dir else {
        return Ok((files, String::new()));
    };
    let dir = dir.trim_end_matches('/');
    for name in dir.split('/') {
        check_name(name)?;
    }
    let prefix = format!("{dir}/");
    let files = files
        .into_iter()
        .filter(|(path, _)| path.starts_with(&prefix))
        .collect();
    Ok((files, prefix))
}

/// Refuses to send a file that is a run's uncommitted edit, as a push does, unless the run is
/// named with `--with-edits`: the Hub is usually public, and such a file can hold a credential.
fn refuse_edits(repo: &Repo, files: &Snapshot, shared: &HashSet<String>) -> Result<()> {
    let mut lines = Vec::new();
    for run in all_runs(repo)? {
        if shared.contains(&run.id) || !ran_on_edits(repo, &run)? {
            continue;
        }
        let edited = edits(repo, &run)?;
        let paths: Vec<&str> = files
            .iter()
            .filter(|(path, leaf)| edited.get(*path).map(|e| e.content) == Some(leaf.content))
            .map(|(path, _)| path.as_str())
            .collect();
        if !paths.is_empty() {
            lines.push(format!(
                "run {} ran on uncommitted edits to {}; `--with-edits {}` sends them",
                run.id,
                clean(&paths.join(", ")),
                run.id
            ));
        }
    }
    if !lines.is_empty() {
        bail!("{}", lines.join("\n"));
    }
    Ok(())
}

fn ran_on_edits(repo: &Repo, run: &Run) -> Result<bool> {
    Ok(match run.version {
        Some(version) => repo.commit(&version)?.tree != run.snapshot,
        None => true,
    })
}

/// The first line of the commit's message, as the Hub commit's title.
fn summary(repo: &Repo, commit: &Id) -> Result<String> {
    let message = repo.commit(commit)?.message;
    Ok(match message.lines().next() {
        Some(first) if !first.trim().is_empty() => clean(first),
        _ => format!("Export of baros commit {}", commit.short()),
    })
}

/// A file to export, with its SHA-256 and how the Hub wants it.
struct Planned<'a> {
    path: &'a str,
    file: FileRef,
    oid: String,
    mode: Mode,
}

fn send(repo: &Repo, hub: &Hub, files: &[(&str, FileRef)], header: Value) -> Result<Exported> {
    let planned = plan(repo, hub, files)?;
    let mut objects: Vec<(String, u64)> = Vec::new();
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    for p in planned.iter().filter(|p| p.mode == Mode::Lfs) {
        if seen.insert(p.oid.as_str()) {
            objects.push((p.oid.clone(), p.file.size));
            sources.push(p);
        }
    }
    let actions = hub.lfs_batch(&objects)?;
    let jobs: Vec<_> = sources.iter().zip(&actions).collect();
    let uploaded = pool::map(WORKERS, &jobs, |(p, action)| {
        upload(repo, hub, &p.oid, &p.file, action)
            .with_context(|| format!("cannot upload {}", clean(p.path)))
    })
    .into_iter()
    .collect::<Result<Vec<bool>>>()?;

    let commit = hub.commit(&commit_body(repo, &planned, header)?)?;
    let kept: Vec<&Planned> = planned.iter().filter(|p| p.mode != Mode::Ignored).collect();
    let sent: Vec<u64> = objects
        .iter()
        .zip(&uploaded)
        .filter(|(_, sent)| **sent)
        .map(|((_, size), _)| *size)
        .collect();
    Ok(Exported {
        files: kept.len(),
        bytes: kept.iter().map(|p| p.file.size).sum(),
        sent: sent.len(),
        sent_bytes: sent.iter().sum(),
        present: objects.len() - sent.len(),
        ignored: planned
            .iter()
            .filter(|p| p.mode == Mode::Ignored)
            .map(|p| clean(p.path))
            .collect(),
        commit,
    })
}

/// Hashes every file and asks the Hub how it wants each, refusing before anything is uploaded
/// an export the commit could not carry.
fn plan<'a>(repo: &Repo, hub: &Hub, files: &[(&'a str, FileRef)]) -> Result<Vec<Planned<'a>>> {
    let digests: Vec<(String, Vec<u8>)> = pool::map(WORKERS, files, |(path, file)| {
        digest(repo, file).with_context(|| format!("cannot read {}", clean(path)))
    })
    .into_iter()
    .collect::<Result<_>>()?;
    let asked: Vec<(&str, u64, &[u8])> = files
        .iter()
        .zip(&digests)
        .map(|((path, file), (_, sample))| (*path, file.size, sample.as_slice()))
        .collect();
    let modes = hub.upload_modes(&asked)?;
    let planned: Vec<Planned> = files
        .iter()
        .zip(digests)
        .zip(modes)
        .map(|((&(path, file), (oid, _)), mode)| Planned {
            path,
            file,
            oid,
            mode,
        })
        .collect();
    if planned.iter().all(|p| p.mode == Mode::Ignored) {
        bail!("the Hub repository's .gitignore leaves out every file");
    }
    let inline: u64 = planned
        .iter()
        .filter(|p| p.mode == Mode::Regular)
        .map(|p| p.file.size)
        .sum();
    if inline > MAX_INLINE {
        bail!(
            "the Hub wants more than 256 MiB of these files inline in one commit; export fewer at a time with --path"
        );
    }
    Ok(planned)
}

/// The commit request: its header, then one line for each file, with the small ones inline.
fn commit_body(repo: &Repo, planned: &[Planned], header: Value) -> Result<Vec<u8>> {
    let mut ndjson = line(json!({"key": "header", "value": header}));
    for p in planned {
        let entry = match p.mode {
            Mode::Ignored => continue,
            Mode::Lfs => json!({
                "key": "lfsFile",
                "value": {"path": p.path, "algo": "sha256", "oid": p.oid, "size": p.file.size},
            }),
            Mode::Regular => {
                let mut content = Vec::with_capacity(p.file.size as usize);
                Content::open(repo, &p.file)?.read_to_end(&mut content)?;
                json!({
                    "key": "file",
                    "value": {"path": p.path, "content": wire::base64(&content), "encoding": "base64"},
                })
            }
        };
        ndjson.extend(line(entry));
    }
    Ok(ndjson)
}

/// Sends one LFS object as `action` asks and returns whether anything was sent.
fn upload(repo: &Repo, hub: &Hub, oid: &str, file: &FileRef, action: &Action) -> Result<bool> {
    match &action.upload {
        Upload::Present => return Ok(false),
        Upload::Whole(link) => hub.put(link, Content::open(repo, file)?, file.size)?,
        Upload::Parts {
            chunk,
            parts,
            complete,
        } => {
            let content = Content::open(repo, file)?;
            hub.put_parts(oid, content, file.size, *chunk, parts, complete)?
        }
    }
    if let Some(verify) = &action.verify {
        hub.verify(verify, oid, file.size)?;
    }
    Ok(true)
}

fn line(value: Value) -> Vec<u8> {
    let mut bytes = value.to_string().into_bytes();
    bytes.push(b'\n');
    bytes
}
