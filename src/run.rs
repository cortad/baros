use std::ffi::CStr;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};

use anyhow::{Context, Result, bail};

use crate::chunk;
use crate::history::commit_snapshot;
use crate::id::Id;
use crate::object::{FileRef, Link, Outcome, Run, Tracker, check_metric_name, check_text};
use crate::output::count;
use crate::redact;
use crate::repo::{Repo, now_ms};
use crate::snapshot::{flatten, write_tree};
use crate::tracker::{self, Ending, Request};
use crate::worktree::{self, Spec};

pub const RUN_ENV: &str = "BAROS_RUN";
pub const METRICS_ENV: &str = "BAROS_METRICS";

pub struct Plan {
    pub message: String,
    pub params: Vec<(String, String)>,
    pub outputs: Vec<Spec>,
    pub command: Vec<String>,
    pub trackers: Request,
}

/// Runs a command and records it: the version and the exact files it ran on, how it ended, the
/// metrics it reported and, when asked, the files it produced. The record is written however the
/// command ends, by exit code or by signal, because a failed run is a result too.
pub fn run(repo: &Repo, plan: Plan) -> Result<Run> {
    let Some((program, args)) = plan.command.split_first() else {
        bail!("nothing to run: put the command after --")
    };
    let message = plan.message.replace("\r\n", "\n");
    check_text(&message, true)?;
    for (key, value) in &plan.params {
        check_metric_name(key).context("parameter names follow the rules for metric names")?;
        check_text(value, false).with_context(|| format!("parameter {key}"))?;
    }
    let author = repo.signature()?;
    let version = repo.head_commit()?;
    let snapshot = write_tree(&repo.store, &worktree::current(repo)?)?;
    let id = new_id()?;
    let linked = tracker::start(&plan.trackers, &id)?;
    let scratch = repo.common.join("runs").join(&id);
    fs::create_dir_all(&scratch)?;
    let metrics = scratch.join("metrics");
    File::create(&metrics)?;

    let started = now_ms();
    let spawned = Command::new(program)
        .args(args)
        .env(RUN_ENV, &id)
        .env(METRICS_ENV, &metrics)
        .envs(linked.env.iter().map(|(name, value)| (name, value)))
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            abandon(&scratch, &linked.links, &id);
            let _ = fs::remove_dir_all(&scratch);
            return Err(e).with_context(|| format!("cannot start {program}"));
        }
    };
    let forwarding = Forward::to(child.id() as i32);
    let status = child.wait()?;
    forwarding.child_ended();
    let ended = now_ms();
    let outcome = match (status.code(), status.signal()) {
        (Some(code), _) => Outcome::Exited(code),
        (None, Some(signal)) => Outcome::Signaled(signal),
        (None, None) => Outcome::Exited(-1),
    };

    let (metrics, series, series_text) = read_metrics(repo, &metrics)?;
    let mut redacted = redact::redact(&plan.command, plan.params);
    let message = redacted.message(&message);
    if !redacted.masked.is_empty() {
        note(format_args!(
            "masked in the record: {}",
            redacted.masked.join(", ")
        ));
    }
    let output = if plan.outputs.is_empty() {
        None
    } else {
        note(format_args!("keeping the outputs of run {id}"));
        keep_outputs(repo, version, &snapshot, &plan.outputs, &id, &message)
            .inspect_err(|e| {
                note(format_args!(
                    "warning: the run is recorded without its outputs: {e:#}"
                ))
            })
            .ok()
    };
    let run = Run {
        id,
        version,
        snapshot,
        output,
        author,
        host: hostname(),
        started,
        ended,
        outcome,
        command: redacted.command,
        params: redacted.params,
        metrics,
        series,
        links: linked.links,
        message,
    };
    let record = repo.store.write(&run.encode())?;
    repo.write_ref(&format!("refs/runs/{}", run.id), &record)?;
    send_to_trackers(&run, &scratch, &series_text);
    drop(forwarding);
    fs::remove_dir_all(&scratch)?;
    Ok(run)
}

/// Sends the linked tracker runs the metrics and how the run ended. The record is written by
/// then, so nothing here changes it or the exit code; what goes wrong is a warning.
fn send_to_trackers(run: &Run, scratch: &Path, series: &str) {
    if run.links.is_empty() {
        return;
    }
    let path = scratch.join("series");
    if let Err(e) = fs::write(&path, series) {
        note(format_args!(
            "warning: the trackers did not get the metrics: {e}"
        ));
        return;
    }
    let ending = Ending {
        run: &run.id,
        outcome: run.outcome,
        ended: run.ended,
        series: &path,
    };
    for said in tracker::finish(&run.links, &ending) {
        note(format_args!("{said}"));
    }
}

/// Closes the MLflow run opened for a command that could not start, so that it does not stay
/// running there. A W&B run only exists once something is sent to it, so it is left alone.
fn abandon(scratch: &Path, links: &[Link], run: &str) {
    let opened: Vec<Link> = links
        .iter()
        .filter(|link| link.tracker == Tracker::Mlflow)
        .cloned()
        .collect();
    let series = scratch.join("series");
    if opened.is_empty() || fs::write(&series, "").is_err() {
        return;
    }
    let ending = Ending {
        run,
        outcome: Outcome::Exited(127),
        ended: now_ms(),
        series: &series,
    };
    tracker::finish(&opened, &ending);
}

/// Appends one value to the metrics of the run this process belongs to.
pub fn metric(name: &str, value: f64, step: Option<u64>) -> Result<()> {
    check_metric_name(name)?;
    let path = std::env::var_os(METRICS_ENV)
        .context("`baros metric` records into a run: start one with `baros run -- <command>`")?;
    let line = match step {
        Some(step) => format!("{name} {value} {step}\n"),
        None => format!("{name} {value}\n"),
    };
    let mut file = OpenOptions::new()
        .append(true)
        .open(&path)
        .context("the run this metric belongs to has ended")?;
    file.write_all(line.as_bytes())?;
    Ok(())
}

type Metrics = (Vec<(String, f64)>, Option<FileRef>, String);

/// Reads what the run reported: `name value [step]` lines, as `baros metric` writes them and as
/// any program can append them to `$BAROS_METRICS`. Returns the last value of each metric and
/// the full series, stored as `step<TAB>name<TAB>value` lines, and those lines.
fn read_metrics(repo: &Repo, path: &Path) -> Result<Metrics> {
    let bytes = fs::read(path)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut last: Vec<(String, f64)> = Vec::new();
    let mut counts: Vec<u64> = Vec::new();
    let mut series = String::new();
    let mut ignored = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let parsed = match fields[..] {
            [name, value] => Some((name, value, None)),
            [name, value, step] => step
                .parse::<u64>()
                .ok()
                .map(|step| (name, value, Some(step))),
            _ => None,
        };
        let Some((name, Ok(value), step)) = parsed
            .filter(|(name, _, _)| check_metric_name(name).is_ok())
            .map(|(name, value, step)| (name, value.parse::<f64>(), step))
        else {
            ignored += 1;
            continue;
        };
        let slot = match last.iter().position(|(n, _)| n == name) {
            Some(slot) => slot,
            None => {
                last.push((name.to_owned(), value));
                counts.push(0);
                last.len() - 1
            }
        };
        last[slot].1 = value;
        let step = step.unwrap_or(counts[slot]);
        counts[slot] += 1;
        series.push_str(&format!("{step}\t{name}\t{value}\n"));
    }
    if ignored > 0 {
        note(format_args!(
            "warning: ignored {} of ${METRICS_ENV}; each line is `name value [step]`",
            count(ignored, "line")
        ));
    }
    if series.is_empty() {
        return Ok((last, None, series));
    }
    let stored = chunk::digest(series.as_bytes(), |id, bytes| repo.store.insert(id, bytes))?;
    Ok((last, Some(stored), series))
}

/// Commits the run's snapshot with the requested outputs added, beside the branch: no branch
/// moves, and the run points at the commit.
fn keep_outputs(
    repo: &Repo,
    version: Option<Id>,
    snapshot: &Id,
    outputs: &[Spec],
    id: &str,
    message: &str,
) -> Result<Id> {
    let mut files = flatten(repo, snapshot)?;
    files.extend(worktree::stored(repo, outputs)?);
    let summary = match message.lines().next() {
        Some(first) if !first.is_empty() => format!("Outputs of run {id}: {first}"),
        _ => format!("Outputs of run {id}"),
    };
    commit_snapshot(repo, &files, version.into_iter().collect(), &summary)
}

/// Thirteen characters of Crockford-style base32 from 65 random bits, so that ids made at the
/// same moment on different machines do not collide.
fn new_id() -> Result<String> {
    const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let mut bytes = [0u8; 9];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let bits = bytes.iter().fold(0u128, |acc, &b| acc << 8 | u128::from(b));
    Ok((0..13)
        .rev()
        .map(|i| ALPHABET[(bits >> (i * 5) & 31) as usize] as char)
        .collect())
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is writable for its full length, and the last byte stays zero.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } == 0;
    let name = CStr::from_bytes_until_nul(&buf)
        .ok()
        .and_then(|c| c.to_str().ok());
    match (ok, name) {
        (true, Some(name)) if !name.is_empty() && !name.contains(['\n', ' ']) => name.to_owned(),
        _ => "unknown".to_owned(),
    }
}

/// Tells the user something while a run is being recorded. A reader of stderr that went away
/// is no reason to lose the record, so a write that fails is let go.
fn note(message: std::fmt::Arguments) {
    let _ = writeln!(std::io::stderr(), "{message}");
}

static CHILD: AtomicI32 = AtomicI32::new(0);

extern "C" fn forward(signal: libc::c_int) {
    let child = CHILD.load(Ordering::Relaxed);
    if child > 0 && signal != libc::SIGINT {
        // SAFETY: kill is async-signal-safe.
        unsafe { libc::kill(child, signal) };
    }
}

/// While it lives, this process outlasts its child. Ctrl-C reaches the child from the terminal
/// and this process waits to record how it ended; a SIGTERM or SIGHUP sent to this process
/// alone, as schedulers and closing terminals send them, is passed on to the child. Once the
/// child has ended, the same signals no longer stop the record from being written, and neither
/// does a reader of this process's output that went away, since SIGPIPE is ignored. A handler
/// rather than SIG_IGN for the others, because an ignored signal would stay ignored in a child.
struct Forward {
    previous: Vec<(libc::c_int, libc::sigaction)>,
}

impl Forward {
    fn to(child: i32) -> Forward {
        CHILD.store(child, Ordering::Relaxed);
        let handler = forward as extern "C" fn(libc::c_int) as libc::sighandler_t;
        let previous = [
            (libc::SIGINT, handler),
            (libc::SIGTERM, handler),
            (libc::SIGHUP, handler),
            (libc::SIGPIPE, libc::SIG_IGN),
        ]
        .into_iter()
        // SAFETY: a zeroed sigaction is a valid empty mask with no flags, and the handler
        // only reads an atomic and calls kill.
        .map(|(signal, handler)| unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler;
            action.sa_flags = libc::SA_RESTART;
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, &action, &mut old);
            (signal, old)
        })
        .collect();
        Forward { previous }
    }

    fn child_ended(&self) {
        CHILD.store(0, Ordering::Relaxed);
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        for (signal, old) in &self.previous {
            // SAFETY: restores the action that was in place before, exactly as the kernel returned it.
            unsafe { libc::sigaction(*signal, old, std::ptr::null_mut()) };
        }
        CHILD.store(0, Ordering::Relaxed);
    }
}
