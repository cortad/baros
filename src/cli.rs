//! The command line: every command, flag and help text `baros --help` shows.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::merge::Side;

/// Version control for models, experiments and data.
#[derive(Parser)]
#[command(name = "baros", version, about, propagate_version = true)]
pub struct Cli {
    /// Run as if baros was started in <path>
    #[arg(short = 'C', global = true, value_name = "path")]
    pub dir: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Create an empty repository
    Init {
        /// Where to create it; the current directory when left out
        path: Option<PathBuf>,
    },
    /// Stage files for the next commit
    Add {
        /// Files or directories; `.` stages everything
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Show staged, changed and untracked files
    Status {
        /// Two-column status codes, one file per line
        #[arg(short, long)]
        short: bool,
    },
    /// Record the staged files as a new version
    Commit {
        /// What the version changes
        #[arg(short, long)]
        message: String,
    },
    /// Show the history of a branch or version, or only the commits that changed some paths
    Log {
        /// Where the history starts; HEAD when left out
        rev: Option<String>,
        /// Show at most this many commits
        #[arg(short = 'n', long, value_name = "count")]
        max_count: Option<usize>,
        /// One line per commit
        #[arg(long)]
        oneline: bool,
        /// Only commits that changed these files or directories, after `--`
        #[arg(last = true, value_name = "path")]
        paths: Vec<String>,
    },
    /// Show a version or a run
    Show {
        /// A run id or a revision; HEAD when left out
        target: Option<String>,
    },
    /// List the files that differ between two versions, and how much of each is new
    Diff {
        /// The version to compare from; HEAD when left out
        from: Option<String>,
        /// The version to compare to; the working tree when left out
        to: Option<String>,
    },
    /// List, create or delete branches
    Branch {
        /// The branch to create or delete; lists branches when left out
        name: Option<String>,
        /// Where a new branch starts; HEAD when left out
        start: Option<String>,
        /// Delete the branch
        #[arg(short, long)]
        delete: bool,
    },
    /// Switch to a branch
    Switch {
        /// The branch to switch to
        branch: String,
        /// Create the branch at HEAD first
        #[arg(short, long)]
        create: bool,
        /// Discard changes to tracked files, and replace untracked files in the way
        #[arg(short, long)]
        force: bool,
    },
    /// Check out a branch, a version or the outputs of a run
    Checkout {
        /// A branch, a revision or a run id
        rev: String,
        /// Discard changes to tracked files, and replace untracked files in the way
        #[arg(short, long)]
        force: bool,
    },
    /// List, create or delete tags, which name a version
    Tag {
        /// The tag to create or delete; lists tags when left out
        name: Option<String>,
        /// The version it names; HEAD when left out
        rev: Option<String>,
        /// Delete the tag
        #[arg(short, long, conflicts_with = "rev")]
        delete: bool,
    },
    /// Get or set a configuration value, such as user.name
    Config {
        /// A key such as user.name or user.email
        key: String,
        /// The value to set; prints the current one when left out
        value: Option<String>,
    },
    /// Run a command and record it: version, parameters, metrics, outputs and outcome
    ///
    /// The record keeps the command line with its credentials masked: values named as
    /// credentials (--hf-token x, HF_TOKEN=x, Authorization: ..., a URL's password), cookies
    /// and values shaped like well-known access tokens. A secret with neither a name nor a
    /// known shape, such as a bare password argument, is kept as given, so pass such secrets
    /// through the environment, which the record leaves out.
    Run {
        /// What the run sets out to find
        #[arg(short, long, default_value = "")]
        message: String,
        /// A parameter to record, as key=value
        #[arg(short, long = "param", value_name = "key=value")]
        params: Vec<String>,
        /// A file or directory the run produces, kept with the run; when none of them exist
        /// at the end, the run is recorded without outputs and a warning says so
        #[arg(short, long = "output", value_name = "path")]
        outputs: Vec<String>,
        /// The command, after `--`
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Record a metric from inside `baros run`
    Metric {
        /// Letters, digits and _ - . / :, such as eval/accuracy
        name: String,
        /// The value; nan and inf are kept as they are
        #[arg(allow_negative_numbers = true)]
        value: f64,
        /// The training step the value belongs to
        #[arg(long)]
        step: Option<u64>,
    },
    /// List runs, newest first, or delete them
    Runs {
        /// Only runs on this version
        rev: Option<String>,
        /// Show at most this many runs
        #[arg(short = 'n', long, value_name = "count", default_value_t = 20)]
        max_count: usize,
        /// Rank the runs by a metric, smallest first, or largest first with a leading -, as
        /// in --sort=-accuracy; runs that did not report it come last
        #[arg(long, value_name = "metric", allow_hyphen_values = true)]
        sort: Option<String>,
        /// Delete these runs from this repository; a copy already pushed stays on the remote,
        /// and the next fetch brings it back. A run with uncommitted edits is kept while a
        /// branch, tag, other run or detached HEAD reaches its outputs, since the run is what
        /// keeps a push from sending them through it
        #[arg(short, long, value_name = "run", num_args = 1.., conflicts_with_all = ["rev", "sort"])]
        delete: Vec<String>,
    },
    /// Delete the runs a retention rule leaves out, then every object nothing reaches any more
    ///
    /// Shows what it would delete and deletes nothing without --apply. A rule applies to runs
    /// that kept outputs: runs without outputs are never deleted by it. Objects stay while a
    /// branch, tag, remote-tracking branch, run, working tree's HEAD or index reaches them. A
    /// chunk stored as a delta against a version that goes is stored whole first.
    ///
    /// Here, gc runs only while no other baros command uses the repository, and stops if one
    /// still does after ten seconds. With --remote it works on the remote instead, under a lease that pushes
    /// from baros 0.3.1 and later respect, and marks each run it deletes so those pushes do
    /// not send it back and fetches do not bring it in. Pushes from earlier versions ignore
    /// both, so upgrade every machine that pushes there first.
    Gc {
        /// Keep the newest <count> runs that kept outputs
        #[arg(long, value_name = "count")]
        keep_last: Option<usize>,
        /// Keep the run with outputs that did best by a metric, smallest first, or largest
        /// first with a leading -, as in --keep-best=-accuracy; repeat it for several metrics
        #[arg(long, value_name = "metric", allow_hyphen_values = true)]
        keep_best: Vec<String>,
        /// Work on this remote instead of here
        #[arg(long, value_name = "remote")]
        remote: Option<String>,
        /// Delete what gc shows
        #[arg(long)]
        apply: bool,
        /// With --remote and --apply, take the lease of a gc on the remote that was stopped
        /// before it finished; taking one from a gc still running can lose a push's objects
        #[arg(long, requires_all = ["remote", "apply"])]
        take_over: bool,
    },
    /// Compare runs or versions side by side: parameters, metrics and files
    Compare {
        /// Runs or revisions; the first is the baseline the others are measured against
        #[arg(required = true, num_args = 2.., value_name = "run-or-rev")]
        subjects: Vec<String>,
    },
    /// Merge a branch or version into the current branch, file by file
    Merge {
        /// The branch or revision to merge
        rev: String,
        /// Which version to keep of a file both sides changed
        #[arg(long, value_enum)]
        prefer: Option<Side>,
    },
    /// Work on several branches at once, each in a working tree of its own that shares this
    /// repository's history, runs and remotes
    Worktree {
        #[command(subcommand)]
        action: Option<WorktreeAction>,
    },
    /// List, add or remove remotes
    Remote {
        #[command(subcommand)]
        action: Option<RemoteAction>,
    },
    /// Send a branch to a remote, with every run and tag it lacks
    ///
    /// A push sends the branch's commits, the tags and runs the remote lacks, and everything
    /// they hold: a run's record, its metrics, its kept outputs and the tracked files it ran on.
    /// Of those files, the ones whose content differs from the commit the run started from, its
    /// uncommitted edits, go without their content, which stays on this machine unless the run
    /// is named with --with-edits. A push that would send it anyway, through a branch, a tag or
    /// a run that reaches the run's outputs, stops and names the files. Edits this repository
    /// does not hold, as in a run fetched without them, are never sent. Both hold only while
    /// the run is here, so `runs --delete` keeps it while such a ref or a detached HEAD is.
    ///
    /// The remote still receives each edited file's name, size and content hash. A short or
    /// guessable value, such as a password or a flag, can be recovered from the hash by trying
    /// guesses, so keep credentials in the environment rather than in tracked files.
    Push {
        /// The remote; origin, or the only one, when left out
        remote: Option<String>,
        /// The branch; the current one when left out
        branch: Option<String>,
        /// Also send the content of <run>'s uncommitted edits, as far as this repository holds
        /// them, whether or not the remote has the run already; repeat it for several runs
        #[arg(long, value_name = "run")]
        with_edits: Vec<String>,
    },
    /// Bring in a remote's branches, runs and tags, leaving file contents until a checkout
    Fetch {
        /// The remote; origin, or the only one, when left out
        remote: Option<String>,
    },
    /// Fetch, then merge a branch of the remote, the current branch's namesake when left out
    Pull {
        /// The remote; origin, or the only one, when left out
        remote: Option<String>,
        /// The remote's branch to bring in; the current branch's name when left out
        branch: Option<String>,
        /// Which version to keep of a file both sides changed
        #[arg(long, value_enum)]
        prefer: Option<Side>,
    },
    /// Make a new repository from a remote and check out its main branch, or its first branch
    /// when it has no main
    Clone {
        /// A directory or an s3://bucket/prefix URL
        url: String,
        /// Where to put the copy; named after the remote when left out
        path: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum WorktreeAction {
    /// Make a working tree at <path> and check out a branch there: a new one with -b, or an
    /// existing one no other working tree has; a new branch named after <path> when neither
    /// is given
    Add {
        /// A new or empty directory
        path: PathBuf,
        /// A branch, a revision or a run to check out; HEAD when left out
        rev: Option<String>,
        /// Create this branch at <rev> and check it out
        #[arg(short = 'b', value_name = "branch")]
        branch: Option<String>,
    },
    /// List the working trees and what each has checked out
    List,
    /// Delete a working tree's files and forget it; its branch and its runs stay
    Remove {
        /// The working tree's directory
        path: PathBuf,
        /// Remove it even with uncommitted changes or files baros does not track
        #[arg(short, long)]
        force: bool,
    },
}

#[derive(Subcommand)]
pub enum RemoteAction {
    /// Add a remote: a directory, or a bucket as s3://bucket/prefix
    Add {
        /// What to call it, such as origin
        name: String,
        /// A directory or an s3://bucket/prefix URL
        url: String,
    },
    /// Forget a remote and its remote-tracking branches
    Remove {
        /// The remote to forget
        name: String,
    },
}
