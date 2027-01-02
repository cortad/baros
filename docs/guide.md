# The baros guide

[Back to the README](../README.md)

baros is a command-line version control system for models, datasets
and experiments, written in Rust.

You can use it in a project you already have. A repository lives in
a directory, and a remote can be another directory or an S3-compatible
object store.

[Installation](#installation) ·
[Commands](#commands) ·
[Experiments](#experiments) ·
[Agents and sweeps](#agents-and-sweeps) ·
[Training jobs](#training-jobs) ·
[Remotes](#remotes) ·
[What gets shared](#what-gets-shared) ·
[How it works](#how-it-works) ·
[Benchmarks](#benchmarks)

## Installation

baros ships as a single executable for Linux and macOS.

### Prebuilt binaries

Download the archive for your machine and its `.sha256` file from
the [v0.3.0 release](https://github.com/cortad/baros/releases/tag/v0.3.0).

| Platform | Archive | Checksum |
|---|---|---|
| macOS, Apple silicon | [aarch64](https://github.com/cortad/baros/releases/download/v0.3.0/baros-v0.3.0-aarch64-apple-darwin.tar.gz) | [SHA-256](https://github.com/cortad/baros/releases/download/v0.3.0/baros-v0.3.0-aarch64-apple-darwin.tar.gz.sha256) |
| macOS, Intel | [x86_64](https://github.com/cortad/baros/releases/download/v0.3.0/baros-v0.3.0-x86_64-apple-darwin.tar.gz) | [SHA-256](https://github.com/cortad/baros/releases/download/v0.3.0/baros-v0.3.0-x86_64-apple-darwin.tar.gz.sha256) |
| Linux, x86_64 | [x86_64](https://github.com/cortad/baros/releases/download/v0.3.0/baros-v0.3.0-x86_64-unknown-linux-gnu.tar.gz) | [SHA-256](https://github.com/cortad/baros/releases/download/v0.3.0/baros-v0.3.0-x86_64-unknown-linux-gnu.tar.gz.sha256) |
| Linux, ARM64 | [aarch64](https://github.com/cortad/baros/releases/download/v0.3.0/baros-v0.3.0-aarch64-unknown-linux-gnu.tar.gz) | [SHA-256](https://github.com/cortad/baros/releases/download/v0.3.0/baros-v0.3.0-aarch64-unknown-linux-gnu.tar.gz.sha256) |

Linux binaries require glibc 2.39 or newer, as on Ubuntu 24.04.

Check the download before unpacking it. Run the check in the directory
containing both files.

For example, on Linux x86_64:

```sh
sha256sum -c baros-v0.3.0-x86_64-unknown-linux-gnu.tar.gz.sha256
```

On macOS with Apple silicon:

```sh
shasum -a 256 -c baros-v0.3.0-aarch64-apple-darwin.tar.gz.sha256
```

Once the check passes, unpack the archive and put the `baros`
executable somewhere on your `PATH`.

On macOS, if you downloaded the archive in a browser, run
`xattr -d com.apple.quarantine baros` once before the first run.

### Install with Cargo

You'll need Rust 1.89 or newer.

```sh
cargo install --locked --git https://github.com/cortad/baros --tag v0.3.0
```

To install the latest unreleased code from `main`:

```sh
cargo install --locked --git https://github.com/cortad/baros
```

### Upgrading to 0.3.0

Version 0.3.0 changes the repository format.

- Once 0.3.0 has stored a chunk as a delta, baros 0.2.x reports that
  chunk as missing, and a checkout cannot bring back a version that was
  never pushed. To go back to 0.2.x, first push every branch you want
  to keep from 0.3.0: a remote receives every chunk whole. A push does
  not send runs' uncommitted edits, so 0.2.x cannot read those 0.3.0
  stored as deltas. Keep 0.3.0 in a repository whose runs' edits you
  still need; sending them with `--with-edits` publishes them.
- Remotes keep the 0.2.x format, so clones on 0.2.2 and 0.3.0 can share
  a remote.
- To keep a repository readable by 0.2.x, run
  `baros config core.deltas false` in it before 0.3.0 stores anything
  there. It stops new deltas and leaves the ones already stored as they
  are.
- If a `baros push --with-edits` with 0.2.2 ever failed, for example
  with "run `baros pull` first", the edits it named may already be on
  the remote, and the next plain push of that run publishes them.
  Revoke any credentials they contained.

From 0.2.1 or earlier, upgrade every clone before anyone pushes with
0.2.2 or later. A fetch or clone with 0.2.1 or earlier fails when the
remote holds a run pushed by 0.2.2 or later with an uncommitted edit to
a file stored in more than one chunk, as a file over 256 KiB can be and
one over 4 MiB always is. Earlier versions sent the full contents of
uncommitted edits, and a clone on 0.2.1 or earlier still does. Those
already pushed remain on the remote. Revoke any credentials they
contained.

See [Deltas](#deltas), [What gets shared](#what-gets-shared) and the
[changelog](../CHANGELOG.md).

## Commands

| Goal | Example |
|---|---|
| Start a repository | `baros init` |
| Start one in a new directory | `baros init project` |
| Stage a script and a dataset | `baros add train.py data` |
| Stage everything | `baros add .` |
| See staged and unstaged changes | `baros status` |
| Get a short listing | `baros status -s` |
| See which files changed and how much is new | `baros diff` |
| Compare two versions | `baros diff main trial` |
| Commit staged files | `baros commit -m "Add training data"` |
| Show the last five commits | `baros log --oneline -n 5` |
| Follow one file's history | `baros log -- models/extractor.bin` |
| Inspect a version | `baros show HEAD` |
| List branches | `baros branch` |
| Start a new branch | `baros switch -c normalize` |
| Switch branches | `baros switch main` |
| Merge a branch | `baros merge normalize` |
| Delete a branch | `baros branch -d normalize` |
| Create a tag | `baros tag v1` |
| Delete a tag | `baros tag -d v1` |
| Restore a version | `baros checkout <revision>` |
| Create a working tree | `baros worktree add ../wider -b wider` |
| List working trees | `baros worktree list` |
| Remove a working tree | `baros worktree remove ../wider` |
| Record a training job | `baros run -o model -- python train.py` |
| Record a metric from a run | `baros metric loss 0.31 --step 100` |
| List recent runs | `baros runs` |
| List runs on a revision | `baros runs main` |
| Find the lowest reported loss | `baros runs --sort loss -n 1` |
| Find the highest reported accuracy | `baros runs --sort=-eval/accuracy -n 1` |
| Inspect a run | `baros show <run>` |
| Compare runs | `baros compare <baseline> <trial>` |
| Recover a run's outputs | `baros checkout <run>` |
| Merge a run into the current branch | `baros merge <run>` |
| Delete a local run | `baros runs -d <run>` |
| See what keeping the last 3 runs and the best by loss frees | `baros gc --keep-last 3 --keep-best loss` |
| Do it | `baros gc --keep-last 3 --keep-best loss --apply` |
| Do it on a remote | `baros gc --remote origin --keep-last 3 --keep-best loss --apply` |
| List remotes | `baros remote` |
| Add a remote | `baros remote add origin /shared/experiments` |
| Push to a remote | `baros push` |
| Fetch new runs | `baros fetch` |
| Bring in a remote branch | `baros pull origin main` |
| Clone a repository | `baros clone /shared/experiments` |

`baros --help` lists all commands. Append `--help` to a command for
its options and arguments.

### Getting started

In the root of an existing project:

```sh
baros init
baros add train.py data
baros status
baros commit -m "Add training script and dataset"
```

Start a branch to try a different way of preparing the data.

```sh
baros switch -c normalize
```

After editing `train.py`, inspect the changes and commit them.

```sh
baros diff
baros add train.py
baros commit -m "Normalize inputs before training"
baros log --oneline
```

For each file that changed, `diff` reports how many bytes are new.
It hashes the working tree without storing anything.

Bring the change back into `main` and delete the branch.

```sh
baros switch main
baros merge normalize
baros branch -d normalize
```

`branch -d` prints the commit the branch pointed to and the command
to recreate it.

### Files and directories

`baros log -- <path>` limits history to commits that changed a file
or directory. For example, in a repository with several models:

```sh
baros log -- models/extractor.bin
baros log -- models/
```

`.barosignore` uses `.gitignore` syntax. The `.baros` directory is
always ignored. So is `.git`, whether it's a directory or the file
Git leaves in a worktree or submodule.

`-C` runs a command in another directory.

```sh
baros -C path/to/project status
```

It applies to every command, including the command `baros run` starts.

If you pipe output to a reader that stops early, as in
`baros log | head`, baros exits quietly. A run whose output is cut
short this way still writes its record.

### Author information

Set your name and email address once per repository.

```sh
baros config user.name "Your Name"
baros config user.email you@example.com
```

baros looks for your identity in the following order.

1. `BAROS_AUTHOR_NAME` and `BAROS_AUTHOR_EMAIL`
2. `user.name` and `user.email` in the repository's configuration
3. Your Git configuration
4. Your login name, with no email address

The email address comes from the same source as the name.
`BAROS_AUTHOR_EMAIL` is read only when `BAROS_AUTHOR_NAME` is set.

When baros falls back to your login name, `commit`, `merge`, `pull`
and `run` print it on stderr with instructions for changing it before
writing anything that carries it. `run` does this before starting your
command.

Author information is unverified.

### Switching branches and restoring files

`baros switch` and `baros checkout` refuse to proceed if tracked files
have uncommitted changes.

The exception is `baros switch -c`. It creates a branch at the current
commit and keeps your changes as they are.

Both commands refuse to overwrite a file the index doesn't track, even
if it's ignored. If the file already has exactly the contents and
executable bit being checked out, baros leaves it in place and starts
tracking it.

The same checks apply to `pull` and `merge`. Commit your changes first
and move any untracked files that would be overwritten.

Both `switch` and `checkout` accept `--force`.

> [!WARNING]
> `--force` discards changes to tracked files and replaces untracked
> files in the way.

To discard local changes on `main` and restore its latest commit:

```sh
baros switch --force main
```

If a checkout stops partway through, repeat it with `--force` to
finish it. If a pull or merge stops while updating the working tree,
restore the files to the state recorded on the branch.

```console
$ baros switch --force <branch>
```

Even with `--force`, baros refuses to replace a directory that holds
files the new version doesn't track. It asks you to move it aside.

### Symbolic links

Suppose you move a dataset onto a larger disk and put a symbolic link
to its directory in the working tree.

baros reads the files it already tracks through the link as usual.
It doesn't follow the link to discover new files.

baros never writes or deletes files through a symbolic link. A checkout
that would do so stops before changing any files, even with `--force`.

The error tells you which link to replace with the directory it
points to.

## Experiments

`baros run` takes a command and keeps a record of its execution.

Suppose you want to try two learning rates with a script that writes
its outputs to `checkpoints/`.

```sh
baros run -m "Baseline" -p lr=3e-4 -o checkpoints -- python train.py --lr 3e-4
baros run -m "Lower learning rate" -p lr=1e-4 -o checkpoints -- python train.py --lr 1e-4
```

Everything after `--` is the command to execute.

| Argument | Purpose |
|---|---|
| `-m "Baseline"` | Give the run a message |
| `-p lr=3e-4` | Record a parameter |
| `-o checkpoints` | Keep the files in `checkpoints/` with the run |
| `--lr 3e-4` | Set the learning rate in the training script |

`-p` records a value. Your script still receives its parameters through
its own command-line arguments or configuration.

### What a run records

- The starting commit and a snapshot of all tracked files, including uncommitted changes.
- The command line, message, parameters and metrics.
- The author's name and email address, and the host name.
- The start and end times, and the exit code or signal.
- A commit containing the outputs named with `-o`, if any were kept.

The output commit leaves the current branch where it was. You can
write to the same directory on every run and recover the outputs
of an earlier run later.

If none of the paths named with `-o` exist when the command finishes,
baros warns you and records the run without outputs.

Failed and interrupted runs are recorded too. The command's exit code
passes through to the caller.

See [What gets shared](#what-gets-shared) before pushing.

### Recording metrics

Inside a run, record a metric with `baros metric`.

```sh
baros metric loss 0.31 --step 100
```

Alternatively, append `name value [step]` to the file named by the
`BAROS_METRICS` environment variable.

```sh
echo "loss 0.31 100" >> "$BAROS_METRICS"
```

For example, inside a Python training loop:

```python
import os

with open(os.environ["BAROS_METRICS"], "a") as metrics:
    print("loss", loss, step, file=metrics)
```

Any language that can append to a file can report metrics this way.
baros keeps the full series and the last value of each metric.

If any lines in `$BAROS_METRICS` could not be read, `baros run` prints
a warning.

### Comparing runs

`baros runs` lists the latest 20 runs in reverse chronological order,
with their outcomes, durations and a few metrics.

Use `-n` to change the count. Pass a revision to limit the listing
to runs on that revision.

```sh
baros runs
baros runs main
baros runs -n 50
```

To rank runs by a metric, pass its name to `--sort`.

```sh
baros runs --sort loss -n 5
baros runs --sort=-eval/accuracy
```

Each run is ranked by the last value it reported. The smallest value
comes first. Prefix the name with `-` for the largest first.

Runs without that metric, or with a final value of `NaN`, come last.
If no run reported a usable value, baros says so.

Ranking includes failed runs. Check the outcome before selecting a
run to merge.

Use the IDs from the listing to inspect a run or compare several
side by side.

```console
$ baros show <run>
$ baros compare <baseline> <trial>
```

`compare` accepts two or more runs or revisions. It uses the first
as the reference.

For each run, it shows the version, message, author, host, duration,
outcome and parameters. For each metric, it shows the value, the
difference from the reference and the relative change.

The comparison also lists up to 20 files that differ from the
reference, with a count of the rest. For a file stored in several
chunks, it shows how much is shared with the reference.

If two runs used different copies of the training data, you'll see
that alongside the difference in their results.

### Restoring a run

Pass a run ID to `checkout`.

```console
$ baros checkout <run>
```

If the run kept outputs, this restores them. You can do it while the
outputs are still on disk. Matching untracked files are left in place
and become tracked.

Otherwise, baros restores the files as they were when the run started,
including uncommitted edits. `HEAD` is detached at the starting commit
and the edits appear in `baros status` as changes to be committed.

A run that started before the first commit and kept no outputs has
no starting version to check out.

### Merging a run

```console
$ baros merge <run>
```

This merges the commit holding the run's outputs into the current
branch. That commit includes the tracked files as they were when
the run started.

If the run kept no outputs, `merge` uses the version it ran on.

### Deleting runs

```console
$ baros runs -d <run>...
```

This deletes runs from the current repository. A copy already pushed
stays on the remote. The next fetch brings it back.

Runs that protect uncommitted edits have additional
[deletion rules](#protecting-uncommitted-edits).

Deleting a run removes its record, not its files. `baros gc` frees
the space, and can delete runs by a retention rule first.

### Keeping only some runs

```console
$ baros gc --keep-last 3 --keep-best loss
would delete run 7hq2m0c4kx9te  2027-01-02 09:14 UTC  loss 0.412  Higher learning rate
would delete run 3zv8d1w6npa2r  2027-01-02 08:51 UTC  loss 0.397  Baseline
keeping run k3x9p2mq0b7fd: one of the last 3
keeping run 0c2ngq5t9w1hs: one of the last 3, smallest loss
keeping run m4t7y8e2r6pjd: one of the last 3
would delete 812 objects (1.9 GiB of 2.6 GiB)
nothing was deleted; run again with --apply to delete
$ baros gc --keep-last 3 --keep-best loss --apply
```

gc shows what it would delete and deletes nothing without `--apply`.
The rule applies to runs that kept outputs with `-o`:

- `--keep-last <n>` keeps the newest n.
- `--keep-best <metric>` keeps the one that reported the smallest
  value, and `--keep-best=-<metric>` the largest. Repeat it to keep
  the best by several metrics. A metric no run reported is an error.
- Runs without outputs take little space and are always kept.
- Without a rule, gc deletes no runs and only frees what nothing
  reaches any more, such as the files of runs deleted with
  `baros runs -d`.

An object stays while a branch, tag, remote-tracking branch, run, or
the HEAD or index of any working tree reaches it. A run whose outputs
hold uncommitted edits that a branch or tag reaches is kept, for the
reason [deleting it by hand](#protecting-uncommitted-edits) is
refused, and gc says so.

A checkpoint stored as a delta against a version that gc deletes is
stored whole first, so every version that stays can still be read. gc
reports how much that adds back.

gc runs only while no other baros command uses the repository. A
`baros run` holds the repository until its command ends, so gc stops
after ten seconds with an error while any run is in progress, and
commands started during a gc wait for it to finish.

### Deleting runs on a remote

```console
$ baros gc --remote origin --keep-last 3 --keep-best loss --apply
```

This applies the rule to the runs on the remote, then deletes the
objects no branch, tag or run left there reaches. Each run it
deletes leaves a marker on the remote, so a push from a clone that
still has the run does not send it back, and a fetch does not bring
it in. Both say which of their runs were deleted on the remote;
`baros runs -d` deletes them locally, and `baros gc` frees the space.

While it deletes, gc holds a lease on the remote. A push refuses to
start during it. A push that was already sending when it began waits
for it to end, then sends again anything it removed. If a gc is
stopped before it finishes, pushes refuse until
`baros gc --remote origin --apply --take-over` takes its lease. Take
over only a gc that is no longer running.

baros 0.3.0 and earlier know neither the lease nor the markers. Their
pushes send deleted runs back and can lose objects to a concurrent
gc. Upgrade every machine that pushes to the remote before running gc
there.

## Agents and sweeps

Several people or agents can work in the same repository at once.
Give each its own branch and working tree.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="diagram-agents-dark.png">
  <img alt="Agents train on separate branches and merge the run with the lowest loss." src="diagram-agents-light.png">
</picture>

The [four-agent example](../examples/agents/run.sh) trains a
[small classifier](../examples/agents/train.py) at different learning
rates and merges the best run into `main`.

With `baros` and `python3` on your `PATH`, run the example from the
root of this repository.

```sh
sh examples/agents/run.sh
```

### Starting the jobs

The example creates four working trees. Each job writes its outputs
to a directory named `model/` in its own tree.

```sh
agents=""

for lr in 3 1 0.3 0.1; do
    baros worktree add "../lr-$lr" -b "lr-$lr"
    (
        cd "../lr-$lr" &&
        baros run -m "lr $lr" -p lr=$lr -o model -- \
            python3 train.py --lr "$lr"
    ) &
    agents="$agents $!"
done

for agent in $agents; do
    wait "$agent"
done
```

The jobs run in the background. The example script uses `set -eu`
and waits for them before choosing a run.

### Choosing a run

Back in the original working tree on `main`, rank the results.

```console
$ baros runs --sort loss
40bvhn1ez85n3  2027-01-01 13:02 UTC  e57f6fa7f2  exit 0    447 ms  loss 0.125431  lr 3
54jb7t2sm11pk  2027-01-01 13:02 UTC  e57f6fa7f2  exit 0    362 ms  loss 0.13502   lr 1
6nbf8gvh6b2by  2027-01-01 13:02 UTC  e57f6fa7f2  exit 0    303 ms  loss 0.163912  lr 0.3
kdzh2fpt6eg1k  2027-01-01 13:02 UTC  e57f6fa7f2  exit 0    266 ms  loss 0.21846   lr 0.1
```

All four runs started at `e57f6fa7f2`. They all succeeded. The run
with a learning rate of 3 had the lowest loss.

```console
$ baros merge 40bvhn1ez85n3
fast-forward to e56ad92ad4
```

`main` now contains that run's code and weights.

In the example's fresh repository, the same selection can be
automated.

```sh
best=$(baros runs --sort loss -n 1 | cut -d ' ' -f 1)
baros merge "$best"
```

In an existing repository, remember that `--sort` considers all
matching runs, including older experiments and failed jobs.

### Working trees

Working trees share a repository's history, runs and remotes.
Each has its own `HEAD`, index and files.

| Goal | Command |
|---|---|
| Create a branch at `HEAD` | `baros worktree add ../wider -b wider` |
| Create a branch at another revision | `baros worktree add ../wider -b wider <rev>` |
| Check out an existing branch | `baros worktree add ../wider wider` |
| List working trees | `baros worktree list` |
| Remove a working tree | `baros worktree remove ../wider` |

Without `-b`, a revision other than a branch is checked out with
`HEAD` detached.

With just a path, baros uses the branch named after the directory,
creating it at `HEAD` if necessary.

A branch can be checked out in only one working tree at a time.
If you try to switch to or delete a branch that another working
tree has checked out, baros names that working tree.

`worktree list` shows the commit and branch checked out in each tree.

`worktree remove` deletes the working tree's files and forgets it.
Its branch and runs stay. Unless you pass `--force`, baros refuses
to remove a working tree with uncommitted changes or untracked files,
including ignored files.

If you move a working tree, the next baros command inside it records
its new location. Moving the main working tree breaks the other trees
until you put it back where it was.

A working tree inside another is left out of the outer tree's
`status` and `add`. The same applies to any directory containing
its own repository.

### Sharing a working tree

Agents can also work in the same directory.

`add`, `checkout`, `diff` against the working tree and the snapshot
taken by `run` hold a lock for the duration of that operation.
A second command reports that it's waiting and waits until the
first finishes.

Updates to the index, `HEAD` and references use a separate lock held
only while they're written.

The working tree lock covers the snapshot at the start of a run.
Your training process can continue writing files afterwards.
Use separate working trees when jobs write to the same paths.

## Training jobs

`baros run` starts an ordinary command. You can keep your existing
training script and the tools you already use around it.

### W&B and MLflow

Keep your existing tracker calls in the training script.

```sh
baros run -m "Baseline" -p lr=3e-4 -o checkpoints -- \
    python train.py --lr 3e-4
```

baros records the tracked files that went into the run and the
outputs you asked it to keep.

If you also want to rank the runs in baros, report the same metric
through `$BAROS_METRICS` or `baros metric`.

```python
import os

def report_metric(name, value, step):
    path = os.environ.get("BAROS_METRICS")
    if path:
        with open(path, "a") as metrics:
            print(name, value, step, file=metrics)
```

Call it alongside your existing logging code.

```python
report_metric("eval/loss", validation_loss, step)
```

The environment check lets the same script run outside baros.

W&B and MLflow continue to receive whatever your script sends them.
baros has no built-in integration with either tracker and doesn't
import their metrics.

### Checkpoints

If your training loop writes checkpoints into a directory, pass that
directory to `-o`.

```sh
baros run -o checkpoints -- python train.py
```

When the command finishes, baros keeps the files present in that
directory with the run.

If the script overwrites an intermediate checkpoint before the run
ends, baros cannot recover that intermediate version. Give checkpoints
you want to retain distinct filenames.

You can keep several output paths.

```sh
baros run -o checkpoints -o predictions -- python train.py
```

baros stores identical chunks once. How much space this saves depends
on the bytes shared between versions. A fine-tune with most layers
frozen can reuse much of the base model.

To keep only some runs' checkpoints, as `save_total_limit` does for
one training job, see [keeping only some runs](#keeping-only-some-runs).

### PyTorch DDP

Wrap the launcher once to record the job as one run.

```sh
baros run -o checkpoints -- \
    torchrun --standalone --nnodes=1 --nproc-per-node=4 train.py
```

The launcher starts the workers. Your training code remains responsible
for distributing work, saving checkpoints and deciding which process
reports metrics.

For example, you can have rank zero report the aggregated loss.

baros has no special knowledge of DDP ranks or sharded checkpoint
formats. It stores the files your job leaves at the paths named
with `-o`.

### Slurm

Inside a job allocation, wrap the command you would normally launch.

```sh
baros run -o checkpoints -- srun python train.py
```

Run it from a working tree accessible to the job. If workers report
metrics through `$BAROS_METRICS`, the reporting process must be able
to write to that path.

To share the results through the cluster's filesystem:

```sh
baros remote add origin /shared/experiments
baros push
```

Add the remote once. Subsequent jobs can use `baros push` directly.

### Growing datasets

Commit a dataset before training on it.

```sh
baros add data
baros commit -m "Initial dataset"
```

As more examples arrive, add them to the dataset and commit the
new version.

```sh
baros diff
baros add data
baros commit -m "Add newly labeled examples"
```

`diff` shows how much of each changed file is new. Versions of a
growing file share the chunks they have in common.

Use `baros log -- data/` to follow the dataset's history.

### Rented GPUs

Before releasing a training machine, push the branch and its runs.

```sh
baros push
```

If you want to recover runs that used uncommitted edits elsewhere,
review those files and explicitly send them from the machine that
holds them.

```console
$ baros push --with-edits <run>
```

On your laptop:

```sh
baros fetch
baros runs --sort loss
```

Inspect the results before deciding which weights to download.

```console
$ baros show <run>
$ baros checkout <run>
```

See [What gets shared](#what-gets-shared) for the rules governing
uncommitted edits.

### Continuous integration

A CI job can clone a repository, check out a run and execute your
evaluation script.

For example, with `RUN_ID` supplied by the job:

```sh
set -eu

baros clone /shared/experiments project
cd project
baros checkout "$RUN_ID"
python evaluate.py
```

The remote must hold the files the run needs, including any
uncommitted edits.

Once you've chosen a version to release, give it a tag.

```sh
baros tag v1
```

The tag names the current version. The next push sends it.

## Remotes

A remote can be a directory on a local disk, a cluster's shared
filesystem, a mounted network volume or an S3-compatible object store.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="diagram-remotes-dark.png">
  <img alt="A repository pushing to a folder, cluster disk, network volume or S3." src="diagram-remotes-light.png">
</picture>

> [!IMPORTANT]
> A push sends every run the remote is missing. Read
> [What gets shared](#what-gets-shared) before your first push.

### Directory remotes

To share a repository with other users of a cluster:

```sh
baros remote add origin /shared/experiments
baros push
```

Anyone with access to that directory can clone the repository.

```sh
baros clone /shared/experiments
```

`remote add` converts the directory path to an absolute path,
creates the directory if necessary and writes a small marker
before saving the remote.

A remote holds every object whole. Chunks that your repository keeps as
deltas (see [Deltas](#deltas)) are decoded before they are
uploaded, and `fetch` and `clone` store what they download whole. A
remote takes as much space for a series of checkpoints as the chunks of
every version you push.

### Object stores

Use an `s3://` URL in place of the directory.

```sh
baros remote add origin s3://bucket/experiments
baros push
```

Before writing the marker, `remote add` checks that the store rejects
a second create-only write to the same object and an update with a
stale ETag.

baros relies on both checks to update references safely when several
writers share a remote.

### Managing remotes

Every command that reaches a remote after `remote add` requires
the marker to be present. If you mistype a directory path or bucket
prefix when cloning, baros reports an error instead of treating it
as an empty repository.

```sh
baros remote
baros remote remove origin
```

Use `remote add` and `remote remove` to change remotes.
`baros config` refuses to set `remote.*` keys.

### S3 configuration

#### Permissions

| Resource | Required permissions |
|---|---|
| Bucket | `s3:ListBucket` |
| Objects | `s3:GetObject`, `s3:PutObject`, `s3:DeleteObject` |

Push and fetch list keys. A push that fails after uploading deletes
the objects it created that no ref it wrote points to, and
`baros remote add` deletes the one its compatibility check creates.
`baros gc --remote` needs `s3:DeleteObject` too.
Without `s3:DeleteObject`, a failed push leaves what it sent in the
bucket. In a bucket with versioning, a deleted object stays readable as
a noncurrent version to anyone with `s3:GetObjectVersion` until a
lifecycle rule expires it.

#### Regions

baros looks for the region in the following order.

1. `AWS_REGION`
2. `AWS_DEFAULT_REGION`
3. The active profile's `region` in `~/.aws/config`
4. `us-east-1`

If the bucket is in another region, baros reports which region to set.

#### Credentials

The active profile is `AWS_PROFILE`, or `default`.

baros looks for credentials in this order.

1. `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, along with
   `AWS_SESSION_TOKEN` if present.
2. The active profile's keys in `~/.aws/credentials`.
3. The active profile's `credential_process`.
4. The active profile's IAM Identity Center login through its
   `sso_session` or `sso_start_url`, after `aws sso login`.
5. `AWS_WEB_IDENTITY_TOKEN_FILE` with `AWS_ROLE_ARN`, only for bucket
   endpoints under `amazonaws.com` or `amazonaws.com.cn`. This supports
   EKS service account roles. baros prints the role ARN it signs as
   on stderr.

Both keys must be present to use a key pair. If one is missing, baros
tries the next source.

Profile keys are read only from `~/.aws/credentials`.

If none of these sources supplies keys, baros stops with
`no S3 credentials`.

baros never uses container credentials or EC2 instance roles.
On ECS, EKS with Pod Identity or an EC2 instance, supply credentials
through one of the sources above.

#### Temporary credentials

Temporary keys are renewed 5 minutes before they expire, so a long
push can outlive the original keys.

A `credential_process` helper can prompt for a second factor on the
terminal.

For IAM Identity Center, baros reads the token cached by
`aws sso login`. When the login expires, run `aws sso login` again.
baros doesn't renew the login itself.

#### Other AWS profiles

baros refuses an `AWS_PROFILE` absent from both configuration files,
and profiles that obtain keys through `role_arn`, `credential_source`
or `web_identity_token_file`.

It doesn't read the login cached by `aws login`.

For those profiles, have the AWS CLI supply credentials through
a separate profile in `~/.aws/config`.

```ini
[profile baros]
credential_process = aws configure export-credentials --profile your-profile --format process
```

Then select it.

```sh
export AWS_PROFILE=baros
```

#### S3-compatible endpoints

Set `AWS_ENDPOINT_URL_S3` to use R2, MinIO or another S3-compatible
service.

Bucket names containing dots require this setting on AWS as well.

Endpoints must use HTTPS unless they're on the local machine.

### Fetching and cloning

`fetch` downloads commits, trees, lists of chunks and run records.
The file contents stay on the remote until a checkout or a push to
another remote needs them.

```sh
baros fetch
baros runs
```

You can inspect runs and compare their results after fetching.

`clone` initializes a repository, fetches the history and checks out
`main`, or the first branch if the remote has no `main`.

If a remote reference differs from another only in case, or nests
under another name, `fetch` skips the conflicting reference and prints
a warning naming the other one.

For example, `trial` conflicts with `Trial` and `trial/one`.

`pull` stops if `fetch` skipped the branch it was bringing in, whether
you named that branch explicitly or left it at the current branch's
name. `clone` fails if it skipped the remote's `main`.

### Pushing to a second remote

You can fetch from one remote and push to another without checking
out every version in between.

If the destination lacks chunks that your repository left on other
remotes, baros downloads them first, keeps a local copy and reports
how many it fetched.

The destination receives the complete contents of the files in the
history you push, subject to the
[sharing rules for uncommitted edits](#what-gets-shared).

### Concurrent pushes

Several people or agents can push to the same remote. Each run has
its own reference, so two runs of the same commit can be pushed
independently.

`push` uploads only missing objects, transferring up to 32 at a time.
It includes missing runs and tags.

Before updating a branch, baros checks that every commit already on
the remote branch is in the history you're pushing.

If someone else has updated the branch, baros asks you to pull.

```sh
baros pull
baros push
```

`baros pull origin` brings the current branch's namesake on `origin`
into your branch. `baros pull origin main` brings in `origin`'s
`main` instead.

### Merge conflicts

Both `pull` and `merge` fast-forward when possible. Otherwise, baros
merges the histories file by file and creates a merge commit.

A file changed on only one side takes that side's version. If both
sides changed a file in different ways, the merge stops.

Choose which side's conflicting files to keep with `--prefer ours`
or `--prefer theirs`.

```sh
baros merge trial --prefer ours
```

Or, when pulling a remote branch:

```sh
baros pull origin main --prefer theirs
```

## What gets shared

When you push, the remote receives the branch's commits and every
tag and run it doesn't already have.

Each run includes its record, the tracked files it ran on and any
outputs it kept.

| Item | Shared by default since 0.2.2 |
|---|---|
| Committed files | Yes |
| Run command, message and parameters | Yes, with the masking rules below |
| Metrics and outcome | Yes |
| Author and host name | Yes |
| Outputs kept with `-o` | Yes |
| Contents of uncommitted edits | No |
| Names, sizes and hashes of edited files | Yes |
| Environment variables inherited by the command | No |

### Uncommitted edits

An uncommitted edit is a tracked file whose contents differ from
the commit the run started from.

By default, the contents of those edits stay on the machine that made
the run.

Someone who fetches the run can still inspect its record and compare
it with other runs and versions. For a large edited file, `compare`
shows its size and where the edits stayed.

Checking out or merging the run requires the edits. So does a diff
of an edited file stored in more than one chunk, as a file over
256 KiB can be and one over 4 MiB always is.

When those edits are missing, the error names the run, the files,
the machine they stayed on and who can send them.

To share the edits of one run:

```console
$ baros push --with-edits <run>
```

Repeat `--with-edits` to name several runs.

```console
$ baros push --with-edits <run> --with-edits <another-run>
```

This works even if the remote already has the run. baros can only
send edits held in the current repository.

After every push, baros lists the runs whose edits it sent or kept,
with the paths of the files. For edits left on another machine,
it names that machine.

### Protecting uncommitted edits

A tag or branch pointing to a run's outputs, a commit made on top of
them, or another run started from them can bring the uncommitted
edits along with the outputs commit.

If the destination lacks those edits, the push stops.

baros names each affected run, its files and the tag, branch or run
that reaches them. It prints one command naming all the runs involved.

Review the files before running that command. You can also delete
the relevant tag or run, or push another branch.

The run record lets baros recognize those edits in its outputs commit.
`baros runs --delete` therefore keeps the run while a tag, branch,
another run or a working tree's detached `HEAD` reaches its outputs.

This applies even after you've explicitly sent the edits to one remote.

Remove the reference first, or check out a branch in the working tree
with the detached `HEAD`.

### Credentials in files

The remote still receives the name, size and content hash of each
edited file. A short or guessable value can be recovered from its
hash.

Keep credentials in the environment.

baros stores committed files and saved outputs as written. A credential
in one of those files reaches the remote in full.

Versions before 0.2.2 also sent uncommitted edits in full. Those already
pushed remain on the remote. No baros command removes them. Revoke any
credentials they contained.

### Credential masking

Before writing a run record, baros replaces recognized credentials
with `***`. The command itself receives its original arguments.

| Argument | Recorded as |
|---|---|
| `--hf-token abc123` | `--hf-token ***` |
| `--password=abc123` | `--password=***` |
| `--password='correct horse battery'` | `--password=***` |
| `-p api_key=abc123` | `-p api_key=***` |
| `HF_TOKEN_2=abc123` | `HF_TOKEN_2=***` |
| `OPENAI_API_KEY_PROD=abc123` | `OPENAI_API_KEY_PROD=***` |
| `DB_PASS=abc123` | `DB_PASS=***` |
| `MYSQL_PWD=abc123` | `MYSQL_PWD=***` |
| `GITHUB_PAT=abc123` | `GITHUB_PAT=***` |
| `Authorization: Bearer abc123` | `Authorization:***` |
| `X-Api-Key:abc123` | `X-Api-Key:***` |
| `-u alice:abc123` | `-u alice:***` |
| `--user=alice:abc123` | `--user=alice:***` |
| `-ualice:abc123` | `-ualice:***` |
| `--max_tokens 4096` | `--max_tokens 4096` |
| `-p pad_token_id=0` | `-p pad_token_id=0` |

#### Names

baros splits names into words at punctuation and changes in case,
ignores trailing digits and compares words without regard to case.

A value is masked when any word ends in `token`, `key`, `secret`,
`password`, `passwd`, `passphrase`, `credential`, `credentials`, `auth`,
`authorization`, `sig`, `signature` or `cookie`.

Names ending in the word `pass`, `pwd` or `pat` also qualify.

An exception applies when the last word is `id`, `ids`, `file`, `path`,
`dir`, `cache`, `heads`, `len`, `length`, `limit`, `size` or `count`.

For example, `--auth-header` has its value masked. `max_tokens`,
`tokenizer`, `pad_token_id`, `num_key_value_heads` and
`--no-token-cache` keep theirs.

#### Arguments

The same rules cover several ways of passing values.

- `--flag value` and `--flag=value`. With a separate argument, baros
  masks the next argument unless it's another `--long` flag.
- `NAME=value`, `Name: value` and `Name:value`, including those inside
  another flag's value or a JSON argument.
- Commands passed to `sh -c`.

If a value contains spaces, baros masks it through the end of
the value.

For `sh -c`, baros reads the command one word at a time, keeps quoted
values together and preserves every byte outside the masked values.

If a quote never closes and the command names a credential anywhere,
baros records the whole command given to `sh -c` as `***`.

#### Access tokens

baros recognizes well-known token forms, including those beginning
with `hf_`, `ghp_`, `github_pat_`, `sk-` and `AKIA`, even when the
argument has no name, once they are as long as real keys.

#### Cookies and passwords

baros masks cookies passed as `-b name=value`.

For `-u`, `--user` and `--proxy-user` arguments of the form
`user:password`, baros masks the entire password, including spaces.
This works with separate and attached arguments.

If the username in an attached argument contains a space, everything
after the flag is masked.

In URLs, baros masks the username and password, even if the password
contains an unescaped `/` or `#`.

#### Run messages

The `-m` message is prose. baros masks only values with the form
of a known access token in that message.

After a run, baros prints the names it masked, without their values.

```text
masked in the record: --hf-token, param api_key
```

A secret with neither a name nor a known shape, such as a bare
password argument, is kept as given. Pass such secrets through
the environment, which the record leaves out.

## How it works

baros splits files into chunks whose boundaries depend on their
contents.

Suppose you insert a few bytes near the beginning of a large file.
The offsets of everything that follows have changed. The chunk
boundaries further down can still fall in the same places in the
original data.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="diagram-versions-dark.png">
  <img alt="Two versions of a checkpoint sharing all but one chunk." src="diagram-versions-light.png">
</picture>

Only the new chunk in the second version needs to be stored.
The same applies to identical chunks found in different files.

### Chunking

baros uses a gear hash in the style of FastCDC.

| Chunk size | Value |
|---|---:|
| Minimum | 256 KiB |
| Average | 1 MiB |
| Maximum | 4 MiB |

### Deltas

Between two checkpoints of one training run, every weight changes a
little, so the two versions share no chunks. For a file of 256 KiB or
more, baros stores each new chunk as a delta against the previous version
of the same file: the version the index held when you ran `add`, or when
a run stored its outputs. The chunk's bytes are XORed with the previous
version's bytes at the same offset, then split into four byte planes by
offset modulo 4. This puts the sign and exponent bytes of little-endian
32-bit and 16-bit floats together, and those bytes rarely change. Each
plane is compressed with zstd. A delta is kept only if it takes at most
7/8 of the chunk. Otherwise the chunk is stored whole.

A delta keeps the id of the chunk it stands for. Before a delta is kept,
baros decodes it and checks the result against that id, and stores the
chunk whole if they differ. Reading one decodes it and checks it again.
Reading a chunk decodes at most 16 deltas, counting those its base needs
in turn, and a chunk whose delta would need more is stored whole. Deltas
exist only in your repository's `.baros/objects`. A checkpoint saved
under a new name each time, such as `step-1000.pt`, has no previous
version and is stored whole. To get the saving, keep the latest
checkpoint at one path, such as `checkpoints/latest.pt`, and commit it
after each save.

Deltas cost time. In the [checkpoint benchmark](#a-training-runs-checkpoints),
a commit of a PyTorch checkpoint with Adam's state took about 2.7 times
as long as without deltas, and a checkout about 1.8 times as long. To
store every version whole instead, run `baros config core.deltas false`.

Deltas are new in baros 0.3.0, and baros 0.2.x cannot read them. Once
0.3.0 has stored a chunk as a delta, 0.2.x reports that chunk as
missing, and a checkout cannot bring back a version that was never
pushed. To go back to 0.2.x, first push every branch you want to keep
from 0.3.0: a remote receives every chunk whole. A push does not send
runs' uncommitted edits, so 0.2.x cannot read those 0.3.0 stored as
deltas. Keep 0.3.0 in a repository whose runs' edits you still need;
sending them with `--with-edits` publishes them. See
[Upgrading to 0.3.0](#upgrading-to-030).

### Object storage

Chunks, trees, commits and run records are immutable objects.
Each is stored once under its BLAKE3 hash.

baros writes objects using an atomic rename and checks their hashes
whenever it reads them.

Objects reach disk before baros writes a reference, `HEAD` or index
entry that names them.

### The index

The index caches each file's size, modification time, change time
and inode.

This lets `status` and `add` skip reading the contents of unchanged
files.

### Remote updates

Directory remotes use a lock when updating branches. Object stores
use an `If-Match` conditional write.

baros checks trees received from a remote to ensure every path stays
inside the working tree.

It rejects control characters in names, author fields, host names,
parameters and messages. This prevents another writer from embedding
terminal control sequences in command output.

### Storage limits

baros shares chunks when their contents are identical. If a training
step changes every weight, the next checkpoint may have no chunks
in common with the previous one.

baros has no automatic retention rules or garbage collection.
Deleting a run or branch doesn't provide a way to reclaim its
underlying objects.

Checkout restores a complete version. There's no partial checkout
of an individual file.

## Benchmarks

The benchmarks compare baros, Git, Git LFS and DVC on the same
files. Each tool works in its own directory.

[Command benchmark](../benches/commands.rs) ·
[Training and dataset benchmarks](../benches/workloads/main.rs) ·
[Benchmark helpers](../benches/support/mod.rs) ·
[GitHub Actions workflow](../.github/workflows/bench.yml)

### Summary

| | baros | Git LFS | DVC | Git |
|---|---:|---:|---:|---:|
| Save a 1 GB model after a small edit | **0.94 s** | 7.7 s | 15.1 s | 27.5 s |
| Model and 20 fine-tunes on disk | **1.1 GB** | 5.3 GB | 5.3 GB | 5.3 GB |
| Dataset after 10 appends on disk | **423 MB** | 3.6 GB | 3.6 GB | 3.6 GB |
| Commit one append | **0.44 s** | 1.07 s | 2.04 s | 8.57 s |

The scripts report sizes in binary units, GiB and MiB. The summary
uses the shorter GB and MB labels.

Storage includes the original file and every subsequent version.

### Editing a checkpoint

The command benchmark changes 4 KiB in a 1.0 GiB file and measures
the time to add and commit the result.

This is a favorable case for chunk sharing. A small edit can leave
almost the entire file unchanged.

It says little about the storage required for successive checkpoints
of a model trained from scratch.

### Fine-tuning a model

The workload benchmark simulates 20 fine-tunes of a 256 MiB base
model. Each fine-tune changes the last 4 of its 24 blocks, leaving
the earlier blocks identical to the base.

| Total storage | baros | Git LFS | DVC | Git |
|---|---:|---:|---:|---:|
| Base and 20 fine-tunes | 1.1 GB | 5.3 GB | 5.3 GB | 5.3 GB |

The benchmark generates the file contents to control exactly which
blocks change. The training benchmark below also exercises checkpoints
produced by an actual training loop.

### Growing a dataset

The dataset starts at 256 MiB. The benchmark appends 16 MiB and
commits the result, repeating this 10 times.

| | baros | Git LFS | DVC | Git |
|---|---:|---:|---:|---:|
| Total storage after 10 appends | 423 MB | 3.6 GB | 3.6 GB | 3.6 GB |
| Median time to commit an append | 0.44 s | 1.07 s | 2.04 s | 8.57 s |

Each new version of the dataset shares most of its chunks with the
previous one.

### Training from scratch

The [training benchmark](../benches/workloads/train.rs) trains small
models from scratch, saves checkpoints as training proceeds and
fine-tunes the resulting models with the earlier layers frozen.

When every weight changes, baros can end up storing each checkpoint
in full. Git can use slightly less space because it compresses the
file.

When most layers are frozen, the unchanged weights can be shared.
How much a fine-tune adds depends in part on where the chunk
boundaries fall.

### Full command benchmark

The following results are from
[run 53122119811](https://github.com/cortad/baros/actions/runs/53122119811)
of the [Bench workflow](../.github/workflows/bench.yml).

| Environment | Version |
|---|---|
| Runner | GitHub Actions `ubuntu-24.04` |
| CPU | 2 CPUs, Intel Xeon 6973P-C |
| Memory | 7 GiB |
| baros | 0.1.0 |
| Git | 2.56.1 |
| git-lfs | 3.8.1 |
| DVC | 3.68.0 |

Every cell is the median of three repetitions.

For the two rows that measure the first commit, each repetition starts
with a new repository. For checkout, the benchmark alternates between
the two versions of the checkpoint so that each repetition replaces
the file.

| | baros 0.1.0 | Git | Git LFS | DVC |
|---|---:|---:|---:|---:|
| Add and commit a 1.0 GiB checkpoint | 12.24 s | 25.57 s | **4.48 s** | 15.61 s |
| Status with nothing changed | 1 ms | 1 ms | 1 ms | 270 ms |
| Add and commit after a 4 KiB edit | **935 ms** | 27.54 s | 7.69 s | 15.09 s |
| Bytes stored for that edit | **1.1 MiB** | 1.0 GiB | 1.0 GiB | 1.0 GiB |
| Check out the previous version | 9.48 s | 7.31 s | 8.34 s | **3.84 s** |
| Add and commit 10000 files of 4 KiB | 4.77 s | 1.27 s | **1.23 s** | 1.79 s |
| Status across 10000 unchanged files | 39 ms | **10 ms** | 11 ms | 486 ms |

#### Where baros was faster

After the 4 KiB edit, baros reused the unchanged chunks of the
checkpoint. Adding and committing the change took 935 ms and stored
1.1 MiB. Each of the other tools stored another 1.0 GiB.

#### Where other tools were faster

**First commit.** Git LFS was faster at adding the checkpoint for
the first time. baros waits for every chunk it stores to reach disk
before a commit can refer to it. Git LFS skips that wait.

**Small files.** In this version, committing 10000 small files took
about four times as long as with Git. Waiting for many small writes
to reach disk is expensive.

**Checkout.** DVC was fastest at 3.84 s. Git took 7.31 s, Git LFS
took 8.34 s and baros took 9.48 s. Even though only 4 KiB changed,
baros reconstructs the entire file from its chunks. On ext4, the new
version of the file is written out to disk before checkout finishes.

**Status.** Across 10000 unchanged files, baros took 39 ms, compared
with 10 ms for Git and 11 ms for Git LFS. The benchmark doesn't
isolate the cause of that difference.

These results belong to baros 0.1.0 and the machine above. See the
[changelog](../CHANGELOG.md) for changes to storage and checkout
in later releases.

### A training run's checkpoints

How much space does a series of checkpoints from one training run take,
when every weight changes from one checkpoint to the next?

The [checkpoint benchmark](../benches/checkpoints/main.rs) trains a GPT of
1.3M parameters (4 layers, 160 dimensions, 4 heads, context 64) from
scratch on the bytes of baros's own sources. It uses AdamW and the
learning rate schedule nanoGPT uses for a small character-level model.
It saves a checkpoint every 100 steps for 1000 steps, in two forms:
safetensors with the weights, and a PyTorch file with the weights and
the optimizer state, in the zip layout `torch.save` uses. All ten
versions of each, checked out of baros, load with safetensors 0.8.0 and
`torch.load` from torch 2.16.0, and every tensor equals the one saved.
Each tool
commits the ten checkpoints one after another at the same path, then
checks out every version. The benchmark compares each checkout with the
original checkpoint byte for byte.

These results are from one run on a Mac (macOS, Darwin 25.5). git with
LFS and DVC were not installed there, so they are missing from the
table. The baros 0.2.2 column is the release before deltas, which stores
every version whole. Times compare only within this run.

| 10 checkpoints | baros | baros 0.2.2 | git |
|---|---:|---:|---:|
| safetensors, weights, 4.9 MiB each, 49.2 MiB in all: stored | 41.8 MiB | 49.2 MiB | 45.8 MiB |
| time to commit a checkpoint, median | 77 ms | 36 ms | 178 ms |
| time to check out a version, median | 39 ms | 26 ms | 43 ms |
| time to check out a version, slowest | 53 ms | 28 ms | 46 ms |
| PyTorch, weights and Adam state, 14.8 MiB each, 148.0 MiB in all: stored | 128.2 MiB | 148.0 MiB | 136.1 MiB |
| time to commit a checkpoint, median | 177 ms | 66 ms | 455 ms |
| time to check out a version, median | 64 ms | 35 ms | 102 ms |
| time to check out a version, slowest | 80 ms | 37 ms | 114 ms |

With deltas, baros stored 15% less than 0.2.2 for the safetensors
series and 13% less for the PyTorch series, and 9% and 6% less than
git. The saving is small. After 100 steps of AdamW, the XOR of the low
two bytes of each 32-bit weight does not compress at all. Most of the
saving comes from the plane of sign and exponent bytes, which the XOR
turns mostly into zeros.

Deltas cost time. A commit took about twice as long as with 0.2.2 for
the safetensors series and about 2.7 times as long for the PyTorch
series, and still less than half as long as with git. A checkout took
about 1.5 and 1.8 times as long as with 0.2.2. git's slowest checkout
of the safetensors series was faster than baros's.

To run this benchmark, install git, git-lfs, and DVC, then run the
following from the root of the baros repository. Tools that are not
installed are left out. Set `BAROS_BASELINE` to the path of another
baros binary to add a column for it, and `BAROS_BENCH_SERIES` to a
directory to keep the checkpoints there.

```sh
cargo bench --bench checkpoints
```

### Running the benchmarks

Install Git, Git LFS and DVC. From the root of this repository,
run the command benchmark.

```sh
BAROS_BENCH_MB=1024 cargo bench --bench commands
```

To run the training and dataset benchmarks:

```sh
BAROS_WORKLOAD_MB=256 cargo bench --bench workloads
```

The command benchmark takes the median of three repetitions.

The workload benchmark makes one pass. It reports the median time
to commit an append. The amount stored is stable for the same inputs,
while timings can vary considerably between machines.

Compare timings from the same run. The benchmark leaves out tools
that aren't installed.

To run the benchmarks on GitHub Actions, use the GitHub CLI.

```sh
gh workflow run bench.yml -R cortad/baros -f megabytes=1024 -f workload-megabytes=256
```

The job summary lists the runner, tool versions and results.

## Name

The name *baros* comes from the Greek βάρος, meaning weight.

## License

baros is dual-licensed under the [MIT License](../LICENSE-MIT)
or the [Apache License, Version 2.0](../LICENSE-APACHE), at your option.
