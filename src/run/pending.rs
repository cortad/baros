//! A run's record while its command runs. It is written when the run starts, under a lock the
//! recording process holds, so that a run whose baros was killed, by the OOM killer, `kill -9`
//! or a lost machine, is still recorded, with an unknown outcome, by the next command that
//! lists runs.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};

use super::read_metrics;
use crate::fs::write_atomic_in;
use crate::lock::Lock;
use crate::object::{Outcome, Run};
use crate::repo::Repo;

const RECORD: &str = "record";
const LOCK: &str = "lock";
const METRICS: &str = "metrics";

/// The scratch directory of a run in progress: its pending record and the file its metrics are
/// appended to, locked for as long as the value lives.
pub struct Pending {
    dir: PathBuf,
    _lock: Lock,
}

impl Pending {
    /// Writes `run` as it will be recorded if this process is killed: an unknown outcome and no
    /// outputs.
    pub fn start(repo: &Repo, run: &Run) -> Result<Pending> {
        let dir = repo.common.join("runs").join(&run.id);
        fs::create_dir_all(&dir)?;
        let lock = Lock::try_take(&dir.join(LOCK))?
            .with_context(|| format!("run {} is being recorded already", run.id))?;
        write_atomic_in(&dir.join(RECORD), &run.encode(), false)?;
        File::create(dir.join(METRICS))?;
        Ok(Pending { dir, _lock: lock })
    }

    pub fn metrics(&self) -> PathBuf {
        self.dir.join(METRICS)
    }

    /// Removes the scratch directory, once the run is recorded or did not start.
    pub fn finish(self) -> io::Result<()> {
        fs::remove_dir_all(&self.dir)
    }
}

/// Records every run whose baros process is gone, as far as it got: the metrics it reported
/// and, as its end, the last time it wrote one. A directory without a pending record belongs
/// to an older baros, which may still be running, and is left alone.
pub fn recover(repo: &Repo) -> Result<()> {
    let entries = match fs::read_dir(repo.common.join("runs")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let dir = entry?.path();
        if !dir.join(RECORD).is_file() {
            continue;
        }
        let lock = match Lock::try_take(&dir.join(LOCK)) {
            Ok(Some(lock)) => lock,
            Ok(None) => continue,
            Err(_) if !dir.exists() => continue,
            Err(e) => return Err(e),
        };
        // The run may have been recorded and its directory removed while the lock was opened.
        if !dir.join(RECORD).is_file() {
            continue;
        }
        if let Err(e) = record(repo, &dir) {
            eprintln!("warning: cannot record the run in {}: {e:#}", dir.display());
            continue;
        }
        match (Pending { dir, _lock: lock }).finish() {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

fn record(repo: &Repo, dir: &Path) -> Result<()> {
    let mut run = Run::decode(&fs::read(dir.join(RECORD))?)?;
    let metrics = dir.join(METRICS);
    (run.metrics, run.series) = read_metrics(repo, &metrics)?;
    run.outcome = Outcome::Unknown;
    run.ended = last_written(&metrics)?.max(run.started);
    let record = repo.store.write(&run.encode())?;
    repo.write_ref(&format!("refs/runs/{}", run.id), &record)
}

fn last_written(path: &Path) -> Result<i64> {
    let since_epoch = fs::metadata(path)?.modified()?.duration_since(UNIX_EPOCH)?;
    Ok(i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX))
}
