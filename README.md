# [![baros. Git for the models you train.](docs/banner.png)](#quickstart)

<p align="center">
  <b>Give four agents a branch each. Merge the run with the lowest loss.</b><br>
  Version your model weights and datasets with Git's commands. Keep the exact code behind every experiment.
</p>

<p align="center">
  <a href="#license"><img alt="MIT or Apache 2.0" src="https://img.shields.io/badge/license-MIT_or_Apache_2.0-62676e?style=flat&amp;labelColor=41464d"></a>
  <a href="#quickstart"><img alt="Linux and macOS" src="https://img.shields.io/badge/platform-Linux_%26_macOS-62676e?style=flat&amp;labelColor=41464d"></a>
  <a href="https://www.rust-lang.org"><img alt="Written in Rust" src="https://img.shields.io/badge/written_in-Rust-62676e?style=flat&amp;labelColor=41464d"></a>
</p>

<p align="center">
  <a href="https://github.com/cortad/baros/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/cortad/baros?style=flat&amp;label=Download&amp;color=347d39"></a>
  <a href="https://twitter.com/intent/tweet?text=baros%3A%20Git%20for%20the%20models%20you%20train.&amp;url=https%3A%2F%2Fgithub.com%2Fcortad%2Fbaros"><img alt="Share on X" src="https://img.shields.io/badge/Share_on_X-111111?style=flat&amp;logo=x&amp;logoColor=white"></a>
  <a href="https://www.linkedin.com/sharing/share-offsite/?url=https%3A%2F%2Fgithub.com%2Fcortad%2Fbaros"><img alt="Share on LinkedIn" src="https://img.shields.io/badge/Share_on_LinkedIn-0A66C2?style=flat"></a>
  <a href="https://cortad.com"><img alt="Visit Cortad" src="https://img.shields.io/badge/Visit_Cortad-4A8F00?style=flat"></a>
</p>

<p align="center">
  <a href="#quickstart">Quickstart</a> ·
  <a href="#what-its-for">What it's for</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#commands">Commands</a> ·
  <a href="#experiments">Experiments</a> ·
  <a href="#remotes">Remotes</a>
</p>

## Quickstart

[Download baros for Linux or macOS](https://github.com/cortad/baros/releases/tag/v0.2.2).
It's one executable. There's no server to run.

Or install it with Cargo and Rust 1.89 or newer.

```sh
cargo install --locked --git https://github.com/cortad/baros --tag v0.2.2
```

<details>
<summary><b>Downloads, supported platforms and checksums</b></summary>

| Platform | Download | Checksum |
|---|---|---|
| macOS, Apple silicon | [aarch64](https://github.com/cortad/baros/releases/download/v0.2.2/baros-v0.2.2-aarch64-apple-darwin.tar.gz) | [SHA-256](https://github.com/cortad/baros/releases/download/v0.2.2/baros-v0.2.2-aarch64-apple-darwin.tar.gz.sha256) |
| macOS, Intel | [x86_64](https://github.com/cortad/baros/releases/download/v0.2.2/baros-v0.2.2-x86_64-apple-darwin.tar.gz) | [SHA-256](https://github.com/cortad/baros/releases/download/v0.2.2/baros-v0.2.2-x86_64-apple-darwin.tar.gz.sha256) |
| Linux, x86_64 | [x86_64](https://github.com/cortad/baros/releases/download/v0.2.2/baros-v0.2.2-x86_64-unknown-linux-gnu.tar.gz) | [SHA-256](https://github.com/cortad/baros/releases/download/v0.2.2/baros-v0.2.2-x86_64-unknown-linux-gnu.tar.gz.sha256) |
| Linux, ARM64 | [aarch64](https://github.com/cortad/baros/releases/download/v0.2.2/baros-v0.2.2-aarch64-unknown-linux-gnu.tar.gz) | [SHA-256](https://github.com/cortad/baros/releases/download/v0.2.2/baros-v0.2.2-aarch64-unknown-linux-gnu.tar.gz.sha256) |

Linux binaries require glibc 2.34 or newer.

Download the archive and its `.sha256` file into the same directory.
Check the archive before unpacking it.

On Linux, for example, on x86_64:

```sh
sha256sum -c baros-v0.2.2-x86_64-unknown-linux-gnu.tar.gz.sha256
```

On macOS, for example, on Apple silicon:

```sh
shasum -a 256 -c baros-v0.2.2-aarch64-apple-darwin.tar.gz.sha256
```

Once the check passes, unpack the archive and put the `baros` executable
somewhere on your `PATH`.

</details>

In an existing training project, make your first commit.

```sh
baros init
baros add train.py data
baros commit -m "First training run"
```

Then run your training script as usual, with `baros run` in front of it.

```sh
baros run -p lr=3e-4 -o checkpoints -- python train.py --lr 3e-4
```

You can now change the script and run it again. Even if you never commit
the change, baros remembers which version of the script produced each
checkpoint.

```sh
baros runs
```

Want to try it without a model of your own? The [four-agent example](examples/agents/run.sh)
trains a small classifier in parallel and merges the best run into `main`.
You'll need `python3` and `baros` on your `PATH`.

```sh
git clone --depth 1 --branch v0.2.2 https://github.com/cortad/baros.git
cd baros
sh examples/agents/run.sh
```

If you find baros useful, we'd appreciate a star. [![Star on GitHub](https://img.shields.io/github/stars/cortad/baros?style=social)](https://github.com/cortad/baros)

## What it's for

- **Training in parallel.** Give each agent its own working tree. They can all write to `model/` at the same time and see one another's results.
- **Fine-tuning.** Keep the base model and every variation. A model and 20 fine-tunes took [1.1 GB](#benchmarks) in baros and 5.3 GB in Git LFS.
- **Growing datasets.** Add examples as you collect them. After 10 appends, the entire history took [423 MB](#benchmarks) in baros and 3.6 GB in DVC.
- **Comparing experiments.** Rank runs by any metric. See which files changed between two runs alongside the difference in their results.
- **Rented GPUs.** Train on one machine and browse the results on another. Fetch the whole history without downloading the weights.

## Benchmarks

Saving a new version of a 1 GB model after a small edit took **0.94 s**
with baros and **7.7 s** with Git LFS.

<p align="center">
  <a href="benches/commands.rs">
    <img src="docs/benchmark.png" alt="Time to save a new version after a small edit to a 1 GB model. baros 0.94 s, Git LFS 7.7 s, DVC 15.1 s, Git 27.5 s." width="420">
  </a>
</p>

| | baros | Git LFS | DVC | Git |
|---|---:|---:|---:|---:|
| Save a 1 GB model after a small edit | **0.94 s** | 7.7 s | 15.1 s | 27.5 s |
| Model and 20 fine-tunes on disk | **1.1 GB** | 5.3 GB | 5.3 GB | 5.3 GB |
| Dataset after 10 appends on disk | **423 MB** | 3.6 GB | 3.6 GB | 3.6 GB |
| Commit one append to the dataset | **0.44 s** | 1.07 s | 2.04 s | 8.57 s |

<sub>The small edit changes 4 KiB. The fine-tuning benchmark simulates retraining the last 4 of 24 blocks of a 256 MiB model. The dataset starts at 256 MiB and grows by 16 MiB per append. Storage includes every version. The scripts report binary sizes in GiB and MiB. <a href="benches/commands.rs">Command benchmark</a> · <a href="benches/workloads/main.rs">Training and dataset benchmarks</a> · <a href=".github/workflows/bench.yml">GitHub Actions workflow</a></sub>

**Where it helps.** baros splits files into chunks and stores each chunk
once. If you freeze most of a model during training, the frozen weights
can be shared across every fine-tune.

**Where it doesn't.** If every weight changes between checkpoints,
there may be nothing to share. In our training run from scratch, baros
stored each checkpoint in full. Git used slightly less space because
it compressed the file.

<details>
<summary><b>Where other tools were faster, and the full checkpoint benchmark</b></summary>

These are the results of [run 53122119811](https://github.com/cortad/baros/actions/runs/53122119811)
with baros 0.1.0. The runner was GitHub Actions `ubuntu-24.04` with
2 CPUs (Intel Xeon 6973P-C) and 7 GiB of memory. The other tools were
Git 2.56.1, git-lfs 3.8.1 and DVC 3.68.0.

Each tool worked in its own directory. Every cell is the median of
three repetitions. Each first commit started with a new repository.
Checkout alternated between the two versions so that every repetition
replaced the file.

| | baros 0.1.0 | Git | Git LFS | DVC |
|---|---:|---:|---:|---:|
| Add and commit a 1.0 GiB checkpoint | 12.24 s | 25.57 s | **4.48 s** | 15.61 s |
| Status with nothing changed | 1 ms | 1 ms | 1 ms | 270 ms |
| Add and commit after a 4 KiB edit | **935 ms** | 27.54 s | 7.69 s | 15.09 s |
| Bytes stored for that edit | **1.1 MiB** | 1.0 GiB | 1.0 GiB | 1.0 GiB |
| Check out the previous version | 9.48 s | 7.31 s | 8.34 s | **3.84 s** |
| Add and commit 10000 files of 4 KiB | 4.77 s | 1.27 s | **1.23 s** | 1.79 s |
| Status across 10000 unchanged files | 39 ms | **10 ms** | 11 ms | 486 ms |

**First commit.** Git LFS was faster at adding the checkpoint for the
first time. baros waits for every chunk it stores to reach disk before
a commit can refer to it. Git LFS skips that wait.

**Small files.** In this version, adding and committing 10000 small
files took about four times as long as with Git. Waiting for many
small writes to reach disk is expensive. `status` was also slower than
Git and Git LFS on those files.

**Checkout.** DVC was fastest and baros was slowest in this run.
Even for a 4 KiB change, baros reconstructs the entire file from its
chunks. On ext4, the new version of the file is written out to disk
before checkout finishes.

These timings belong to the version and machine above. The [changelog](CHANGELOG.md)
covers changes to checkout and storage since that release.

</details>

<details>
<summary><b>Run the benchmarks yourself</b></summary>

Install Git, Git LFS and DVC. From the root of this repository, run:

```sh
BAROS_BENCH_MB=1024 cargo bench --bench commands
BAROS_WORKLOAD_MB=256 cargo bench --bench workloads
```

The first measures ordinary version control operations. The second
measures fine-tunes and growing datasets, and trains small models from
scratch and with layers frozen.

The command benchmark takes the median of three repetitions. The
workload benchmark makes one pass and reports the median time for an
append. Compare timings from the same run, since machines and disks
differ.

To run both on GitHub Actions, use the GitHub CLI.

```sh
gh workflow run bench.yml -R cortad/baros -f megabytes=1024 -f workload-megabytes=256
```

The job summary includes the runner, tool versions and results.
The benchmarks leave out tools that aren't installed.

</details>

## Commands

If you use Git, you already know most of baros.

| Goal | Example |
|---|---|
| Start a repository | `baros init` |
| Stage a script and a dataset | `baros add train.py data` |
| See what's changed | `baros status -s` |
| See how many bytes are new | `baros diff` |
| Save a version | `baros commit -m "Add training data"` |
| See the last five commits | `baros log --oneline -n 5` |
| Follow one model's history | `baros log -- models/extractor.bin` |
| Try an idea on a new branch | `baros switch -c normalize` |
| Give an agent its own working tree | `baros worktree add ../wider -b wider` |
| Train a model and keep its weights | `baros run -o model -- python train.py` |
| Find the run with the lowest loss | `baros runs --sort loss -n 1` |
| Find the highest accuracy | `baros runs --sort=-eval/accuracy -n 1` |
| Inspect a run | `baros show <run>` |
| Compare two experiments | `baros compare <baseline> <trial>` |
| Recover a run's outputs | `baros checkout <run>` |
| Bring a run into your branch | `baros merge <run>` |
| Send your work to a remote | `baros push` |
| Get the latest runs | `baros fetch` |

`baros --help` lists every command. For the options of a particular
command, try `baros run --help`.

<details>
<summary><b>Branches, tags and everyday commands</b></summary>

To try a different way of preparing your data, start a branch.

```sh
baros switch -c normalize
```

Edit `train.py`, inspect the changes and commit them.

```sh
baros diff
baros add train.py
baros commit -m "Normalize inputs before training"
baros log --oneline
```

Bring the change back into `main` and delete the branch.

```sh
baros switch main
baros merge normalize
baros branch -d normalize
```

`branch -d` prints the commit the branch pointed to and the command to
recreate it.

- `baros branch` lists branches. `baros tag` lists tags.
- `baros tag -d <name>` deletes a tag.
- `baros checkout` accepts a branch, a commit or a run ID.
- `baros log -- <path>` limits history to a file or directory.
- `baros diff` hashes the working tree without storing anything. For
  each changed file, it reports how many bytes are new.
- `baros -C path/to/project status` runs `status` in another directory.
  `-C` applies to every command, including the command `baros run` starts.
- `.barosignore` uses `.gitignore` syntax. baros always ignores `.baros`
  and `.git`, including the `.git` file in a worktree or submodule.

If a reader stops early, as in `baros log | head`, baros exits quietly.
A run still writes its record if its output is cut short this way.

</details>

<details>
<summary><b>Switching branches and restoring files</b></summary>

`switch` and `checkout` refuse to proceed with uncommitted changes to
tracked files. `switch -c` is the exception. It creates the new branch
at the current commit and keeps your changes.

Both commands refuse to overwrite untracked files, including ignored
ones. If a file already has exactly the contents and executable bit
being checked out, baros leaves it in place and starts tracking it.

The same checks apply to `pull` and `merge`. Commit your changes first
and move any untracked files that would be overwritten.

**`--force` discards changes to tracked files and replaces untracked
files in the way.** Both `switch` and `checkout` accept it.

To discard local changes on `main` and restore its latest commit:

```sh
baros switch --force main
```

If a checkout stops partway through, repeat it with `--force`. If a
pull or merge stops while updating the working tree, restore the files
to the state recorded on the branch.

```console
$ baros switch --force <branch>
```

Even with `--force`, baros refuses to replace a directory containing
files the new version doesn't track. It asks you to move it aside.

**Symbolic links.** If you move a dataset onto a larger disk and put
a symbolic link to its directory in the working tree, baros reads the
files it already tracks through the link. It doesn't follow the link
to discover new files.

baros never writes or deletes files through a symbolic link. A checkout
that would do so stops before changing any files, even with `--force`.
The error names the link to replace with the directory it points to.

</details>

<details>
<summary><b>Author information</b></summary>

Set your name and email once per repository, after `baros init`.

```sh
baros config user.name "Your Name"
baros config user.email you@example.com
```

baros looks for your identity in this order.

1. `BAROS_AUTHOR_NAME` and `BAROS_AUTHOR_EMAIL`
2. `user.name` and `user.email` in the repository's configuration
3. Your Git configuration
4. Your login name, with no email address

The email comes from the same source as the name. `BAROS_AUTHOR_EMAIL`
is read only when `BAROS_AUTHOR_NAME` is set.

When baros falls back to your login name, `commit`, `merge`, `pull`
and `run` print it on stderr with instructions for changing it before
writing anything that carries it. `run` does this before starting your
command.

Author information is unverified.

</details>

## Experiments

Two runs can start from the same commit and produce different models.
Sometimes the only difference is a line you changed between runs and
never committed.

`baros run` keeps a snapshot of the tracked files at the start of each
run, including those edits.

```sh
baros run -m "Baseline" -p lr=3e-4 -o checkpoints -- python train.py --lr 3e-4
baros run -m "Lower learning rate" -p lr=1e-4 -o checkpoints -- python train.py --lr 1e-4
```

Everything after `--` is your command. `--lr` sets the learning rate
in the script. `-p` records it as a parameter of the experiment.
`-o` tells baros which outputs to keep.

You can write to the same directory on every run and still recover
the weights from any of them.

### Training with several agents

Give each agent its own branch and working directory. All the working
trees share one repository, so each agent can see the results of the
others as they come in.

Here's how the [four-agent example](examples/agents/run.sh) starts
four training jobs at different learning rates.

```sh
for lr in 3 1 0.3 0.1; do
    baros worktree add "../lr-$lr" -b "lr-$lr"
    (
        cd "../lr-$lr" &&
        baros run -m "lr $lr" -p lr=$lr -o model -- \
            python3 train.py --lr "$lr"
    ) &
done
wait
```

Back on `main`, rank the runs by loss.

```console
$ baros runs --sort loss
40bvhn1ez85n3  2027-01-01 13:02 UTC  e57f6fa7f2  exit 0    447 ms  loss 0.125431  lr 3
54jb7t2sm11pk  2027-01-01 13:02 UTC  e57f6fa7f2  exit 0    362 ms  loss 0.13502   lr 1
6nbf8gvh6b2by  2027-01-01 13:02 UTC  e57f6fa7f2  exit 0    303 ms  loss 0.163912  lr 0.3
kdzh2fpt6eg1k  2027-01-01 13:02 UTC  e57f6fa7f2  exit 0    266 ms  loss 0.21846   lr 0.1
```

All four started at `e57f6fa7f2`. The run with a learning rate of 3
had the lowest loss. To bring its code and weights into `main`, merge
the run by ID.

```console
$ baros merge 40bvhn1ez85n3
fast-forward to e56ad92ad4
```

The other three runs are still there. You can go back to any of them
and try something else.

<details>
<summary><b>Working trees</b></summary>

Each working tree has its own `HEAD`, index and files. The repository's
history, runs and remotes are shared.

| Goal | Command |
|---|---|
| Start a new branch at `HEAD` | `baros worktree add ../wider -b wider` |
| Start a new branch at another revision | `baros worktree add ../wider -b wider <rev>` |
| Check out an existing branch | `baros worktree add ../wider wider` |
| See all working trees | `baros worktree list` |
| Remove a working tree | `baros worktree remove ../wider` |

Without `-b`, a revision other than a branch is checked out with `HEAD`
detached. With just a path, baros uses the branch named after the
directory, creating it at `HEAD` if necessary.

A branch can be checked out in only one working tree at a time. If you
try to switch to or delete a branch held by another working tree,
baros tells you where it is.

Removing a working tree deletes its files. Its branch and runs stay.
Unless you pass `--force`, baros refuses to remove a working tree with
uncommitted changes or untracked files, including ignored files.

If you move a working tree, the next baros command inside it records
its new location. Moving the main working tree breaks the others until
you put it back where it was.

A working tree inside another is left out of the outer tree's `status`
and `add`. The same applies to any directory containing its own
repository.

</details>

<details>
<summary><b>What a run records</b></summary>

- The starting commit and a snapshot of every tracked file, including uncommitted changes.
- The command line, message, parameters and metrics.
- The author's name and email address, and the host name.
- The start and end times, and the exit code or signal.
- A commit containing the outputs named with `-o`, if any were kept.

The output commit leaves the current branch where it was. If none of
the paths named with `-o` exist when the command finishes, baros warns
you and records the run without outputs.

Failed and interrupted runs are recorded too. The command's exit code
passes through to the caller.

See [What gets shared](#what-gets-shared) before pushing a run.

</details>

<details>
<summary><b>Recording metrics from any language</b></summary>

Inside a run, record a metric with `baros metric`.

```sh
baros metric loss 0.31 --step 100
```

Or append `name value [step]` to the file named by `BAROS_METRICS`.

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

</details>

<details>
<summary><b>Ranking, comparing and recovering runs</b></summary>

`baros runs` shows the latest 20 runs, newest first, with their outcomes,
durations and a few metrics. Use `-n` to change the count or give it a
revision to limit the results.

```sh
baros runs
baros runs main
baros runs --sort loss -n 5
baros runs --sort=-eval/accuracy
```

`--sort` ranks runs by the last value they reported for a metric.
The smallest value comes first. Prefix the metric with `-` for the
largest first. Runs without that metric come last. If no run reported
it, baros says so.

Use the IDs from the listing to inspect a run or compare several
side by side.

```console
$ baros show <run>
$ baros compare <baseline> <trial>
```

`compare` accepts two or more runs or revisions. It uses the first as
the reference and shows the following for each.

- Version, message, author, host, duration, outcome and parameters.
- Each metric's value, its difference from the reference and its relative change.
- Up to 20 files that differ, with a count of the rest. For files stored
  in several chunks, it shows how much is shared with the reference.

**Checkout.** `baros checkout <run>` restores the outputs the run kept.
You can do this while the outputs are still on disk. Matching untracked
files are left in place and become tracked.

If the run kept no outputs, checkout restores the files as they were
when it started, including uncommitted edits. `HEAD` is detached at
the starting commit and the edits appear as changes to be committed.

**Merge.** `baros merge <run>` merges the commit holding the run's
outputs into your current branch, or the version it ran on if it kept
no outputs.

**Delete.** `baros runs -d <run>...` deletes runs from this repository.
A copy already pushed stays on the remote. The next fetch brings it
back. Runs that protect uncommitted edits have additional
[deletion rules](#what-gets-shared).

</details>

## Remotes

A folder is enough. It can be on another disk, a cluster's shared
filesystem or a mounted network volume.

```sh
baros remote add origin /shared/experiments
baros push
```

Anyone with access to that folder can clone the repository.

```sh
baros clone /shared/experiments
```

For S3 or an S3-compatible store, use a bucket URL instead.

```sh
baros remote add origin s3://bucket/experiments
baros push
```

**Before your first push**, read [What gets shared](#what-gets-shared).
A push includes every run the remote is missing. Uncommitted edits
have separate sharing rules.

### Working on several machines

Train on a rented GPU, push when the job finishes, then run the following
on your laptop.

```sh
baros fetch
baros runs --sort loss
```

You can inspect and compare the results immediately. `fetch` downloads
the history and run records, including trees and lists of chunks.
The file contents stay on the remote until a checkout or a push to
another remote needs them.

If the run used uncommitted edits, send them from the training machine
with `baros push --with-edits <run>` before checking it out elsewhere.

<details>
<summary><b>Adding, changing and cloning remotes</b></summary>

`baros remote add` converts a directory path to an absolute path,
creates the directory if necessary and writes a small marker before
saving the remote.

Every other command that reaches the remote requires that marker.
A mistyped directory or bucket prefix produces an error instead of
an empty repository.

Use `baros remote add` and `baros remote remove` to change remotes.
`baros config` refuses to set `remote.*` keys.

`clone` initializes a repository, fetches its history and checks out
`main`, or the first branch if the remote has no `main`.

`fetch` skips a reference whose name differs from another only in case,
or nests under another. For example, `trial` conflicts with `Trial`
and `trial/one`. The warning names the conflicting reference.

`pull` stops if `fetch` skipped the branch it was bringing in, whether
you named that branch explicitly or left it at the current branch's
name. `clone` fails if `fetch` skipped the remote's `main`.

You can fetch from one remote and push to another without checking
out the versions in between. If the destination lacks chunks that
your repository left on other remotes, baros downloads them first,
keeps a local copy and reports how many it fetched.

The destination receives the complete history you push, subject to
the [sharing rules for uncommitted edits](#what-gets-shared).

</details>

### S3 configuration

baros works with S3-compatible stores, including R2 and MinIO.
Set `AWS_ENDPOINT_URL_S3` to use a custom endpoint. Bucket names
containing dots require this setting on AWS as well.

Endpoints must use HTTPS unless they're on the local machine.

<details>
<summary><b>Permissions and compatibility checks</b></summary>

| Resource | Required permissions |
|---|---|
| Bucket | `s3:ListBucket` |
| Objects | `s3:GetObject`, `s3:PutObject`, `s3:DeleteObject` |

Push and fetch list keys. Only `baros remote add` deletes an object,
to remove the one created by its compatibility check.

Before writing the remote marker, baros checks that the store rejects
a second create-only write to the same object and an update with a
stale ETag. It relies on both checks to update references safely when
several writers share a remote.

</details>

<details>
<summary><b>AWS regions, profiles and credentials</b></summary>

baros looks for the region in the following order.

1. `AWS_REGION`
2. `AWS_DEFAULT_REGION`
3. The active profile's `region` in `~/.aws/config`
4. `us-east-1`

If the bucket is in another region, baros reports which region to set.

The active profile is `AWS_PROFILE`, or `default`. baros looks for
credentials in the following order.

1. `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, with `AWS_SESSION_TOKEN` if present.
2. The active profile's keys in `~/.aws/credentials`.
3. The active profile's `credential_process`.
4. The active profile's IAM Identity Center login through `sso_session`
   or `sso_start_url`, after `aws sso login`.
5. `AWS_WEB_IDENTITY_TOKEN_FILE` with `AWS_ROLE_ARN`, only for bucket
   endpoints under `amazonaws.com` or `amazonaws.com.cn`. This supports
   EKS service account roles. baros prints the role ARN it signs as
   on stderr.

Both keys must be present to use a key pair. If one is missing, baros
tries the next source. Profile keys are read only from
`~/.aws/credentials`.

If none of these sources supplies keys, baros stops with
`no S3 credentials`. It never uses container credentials or EC2 instance
roles. On ECS, EKS with Pod Identity or an EC2 instance, supply
credentials through one of the sources above.

Temporary keys are renewed 5 minutes before they expire. A
`credential_process` helper can prompt for a second factor on the
terminal.

For IAM Identity Center, baros reads the token cached by `aws sso login`.
When that login expires, run `aws sso login` again. baros doesn't
renew the login itself.

baros refuses an `AWS_PROFILE` absent from both configuration files,
and profiles that obtain keys through `role_arn`, `credential_source`
or `web_identity_token_file`. It doesn't read the login cached by
`aws login`.

For those profiles, have the AWS CLI supply the credentials through
a separate profile in `~/.aws/config`.

```ini
[profile baros]
credential_process = aws configure export-credentials --profile your-profile --format process
```

Then set `AWS_PROFILE=baros`.

</details>

### Concurrent pushes

Several people or agents can push to the same remote. Each run has
its own reference, so two runs of the same commit can be pushed
independently.

`push` uploads only missing objects, transferring up to 32 at a time.
Before updating a branch, baros checks that every commit already on
the remote branch is in the history you're pushing.

If someone else has updated the branch, baros asks you to pull.

```sh
baros pull
baros push
```

<details>
<summary><b>Merging changes and working in the same directory</b></summary>

`baros pull origin` brings the current branch's namesake on `origin`
into your branch. `baros pull origin main` brings in `origin`'s
`main` instead.

Both `pull` and `merge` fast-forward when possible. Otherwise, baros
merges the histories file by file and creates a merge commit.

A file changed on only one side takes that side's version. If both
sides changed a file in different ways, the merge stops. Choose which
side's files to keep with `--prefer ours` or `--prefer theirs`.

On one machine, agents can use separate working trees or share one.

In a shared working tree, `add`, `checkout`, `diff` against the working
tree and the snapshot taken by `run` hold a lock for the duration of
that operation. A second command reports that it's waiting and waits
until the first finishes.

Updates to the index, `HEAD` and references use a separate lock held
only while they're written.

</details>

## What gets shared

A push sends the branch's commits, missing tags and **every run the
remote doesn't already have**. Each run includes its record, the
tracked files it ran on and any outputs it kept.

Since baros 0.2.2, the contents of uncommitted edits stay on the
machine that made the run unless you explicitly send them.

```console
$ baros push --with-edits <run>
```

The remote still receives each edited file's name, size and content
hash. Keep credentials in the environment. A short or guessable secret
can be recovered from its hash.

**Committed files and saved outputs are shared as written.** Credential
masking applies to the run record.

<details>
<summary><b>Sharing uncommitted edits and recovering runs on another machine</b></summary>

An uncommitted edit is a tracked file whose contents differ from the
commit the run started from.

Someone who fetches the run without those edits can still inspect
its record and compare it with other runs and versions. For a large
edited file, `compare` shows its size and where the edits stayed.

Checking out or merging the run requires the edits. So does a diff
of an edited file of 256 KiB or more. If the edits are missing, the
error names the run, the files, the machine that holds them and who
can send them.

Repeat `--with-edits` to share edits from several runs.

```console
$ baros push --with-edits <run> --with-edits <another-run>
```

This works even if the remote already has the run. baros can only
send edits held in the current repository.

After every push, baros lists the runs whose edits it sent or kept,
with the paths of the files. For edits left on another machine, it
names that machine.

**When a push stops.** A tag or branch pointing to a run's outputs,
a commit made on top of them, or another run started from them can
bring the uncommitted edits along with the outputs commit.

If the destination lacks those edits, the push stops. baros names
each affected run, its files and what reaches them. It prints one
command that names all the runs involved.

Review the files before running that command. You can also delete
the relevant tag or run, or push another branch.

**When a run can't be deleted.** The run record lets baros recognize
the edits in its outputs commit. `baros runs --delete` therefore keeps
the run while a tag, branch, another run or a working tree's detached
`HEAD` reaches those outputs. This applies even after you've explicitly
sent the edits to one remote.

Remove the reference first, or check out a branch in the working tree
with the detached `HEAD`.

**Earlier versions.** Versions before 0.2.2 sent uncommitted edits in
full. Runs already pushed with those versions still carry the edits
on the remote. No baros command removes them. Revoke any credential
they contained.

</details>

<details>
<summary><b>Which credentials baros masks in a run record</b></summary>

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

**Names.** baros splits names into words at punctuation and changes
in case, ignores trailing digits and compares words without regard
to case.

A value is masked when any word ends in `token`, `key`, `secret`,
`password`, `passwd`, `passphrase`, `credential`, `credentials`, `auth`,
`authorization`, `sig`, `signature` or `cookie`. Names ending in the
word `pass`, `pwd` or `pat` also qualify.

An exception applies when the last word is `id`, `ids`, `file`, `path`,
`dir`, `cache`, `heads`, `len`, `length`, `limit`, `size` or `count`.

For example, `--auth-header` is masked. `max_tokens`, `tokenizer`,
`pad_token_id`, `num_key_value_heads` and `--no-token-cache` keep
their values.

**Arguments.** The rules cover `--flag value`, `--flag=value`,
`NAME=value`, `Name: value` and `Name:value`, including values inside
another flag or a JSON argument.

With a separate argument, baros masks the next argument unless it's
another `--long` flag. A value containing spaces is masked through
its end.

**Shell commands.** For `sh -c`, baros reads the command one word at
a time, keeps quoted values together and preserves every byte outside
the masked values. If a quote never closes and the command names a
credential anywhere, baros records the entire command line as `***`.

**Access tokens.** baros recognizes well-known token forms, including
those beginning with `hf_`, `ghp_`, `github_pat_`, `sk-` and `AKIA`,
even when the argument has no name.

**Cookies and passwords.** baros masks cookies passed as `-b name=value`.
For `-u`, `--user` and `--proxy-user` arguments of the form
`user:password`, it masks the entire password, including spaces. This
works with separate and attached arguments. If the username in an
attached argument contains a space, everything after the flag is masked.

In URLs, baros masks the username and password, even if the password
contains an unescaped `/` or `#`.

**Run messages.** The `-m` message is prose. baros masks only values
with the form of a known access token in that message.

After a run, baros prints the names it masked, without their values.

```text
masked in the record: --hf-token, param api_key
```

A secret with neither a name nor a known shape, such as a bare password
argument, is kept as given. Pass such secrets through the environment,
which the record leaves out.

</details>

## How it works

A small change near the beginning of a large file can move everything
that follows it. baros chooses chunk boundaries by looking at the
contents of the file, so it can recognize the same data even when
it moves.

<details>
<summary><b>How two versions of a checkpoint share their data</b></summary>

![Two versions of a checkpoint sharing all but one chunk](docs/how-it-works.svg)

Only the new chunk in the second version needs to be stored.
Identical chunks in different files are shared too.

baros uses a gear hash in the style of FastCDC. Chunks have a minimum
size of 256 KiB, an average of 1 MiB and a maximum of 4 MiB.

Chunks, trees, commits and run records are immutable objects, stored
once under their BLAKE3 hashes. baros writes objects using an atomic
rename and checks their hashes whenever it reads them.

Objects reach disk before baros writes any reference, `HEAD` or index
entry that names them.

The index caches each file's size, modification time, change time
and inode. This lets `status` and `add` skip reading unchanged files.

Directory remotes use a lock when updating branches. Object stores
use an `If-Match` conditional write.

baros checks trees received from a remote to ensure every path stays
inside the working tree. It rejects control characters in names,
author fields, host names, parameters and messages to prevent another
writer from embedding terminal control sequences in command output.

</details>

## Good to know

- **Full training runs.** When every weight changes, expect to store a full checkpoint each time.
- **Uncommitted edits.** They stay local by default in 0.2.2. Read [what gets shared](#what-gets-shared) before pushing.
- **Upgrading.** Upgrade every clone to 0.2.2 before anyone pushes with it. Older versions can fail to fetch or clone runs with large uncommitted edits.
- **Credentials.** Put secrets in the environment. Files and saved outputs retain their original contents.
- **Platforms.** baros runs on Linux and macOS.

## Docs

[Commands](#commands) ·
[Training with agents](#training-with-several-agents) ·
[Experiments](#experiments) ·
[S3 setup](#s3-configuration) ·
[Sharing rules](#what-gets-shared) ·
[How it works](#how-it-works) ·
[Changelog](CHANGELOG.md)

## Build from source

<details>
<summary>Install the latest unreleased code from <code>main</code></summary>

You'll need Rust 1.89 or newer.

```sh
cargo install --locked --git https://github.com/cortad/baros
```

For the released version, use the pinned command in
[Quickstart](#quickstart).

</details>

## License

Choose either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE).

## Why it exists

Two experiments can start from the same commit and produce entirely
different models. We wanted to be able to take either result, go back
to exactly what produced it and start the next experiment from there.

The name *baros* comes from the Greek βάρος, meaning weight.

Built by [Cortad](https://cortad.com).
