# baros

baros is a version control system for models, datasets, and experiments,
written in Rust.

Suppose you run a training script twice, making a small change to it between
runs. If you haven't committed the change, both runs will point to the same
commit. baros keeps a copy of the script as it was at the start of each run,
so you can still tell which version produced which checkpoint.

```sh
baros run -p lr=3e-4 -o checkpoints -- python train.py --lr 3e-4
```

You can compare runs, check out their outputs, and push them to a shared
repository. Versions of a file share the parts they have in common, and you
can fetch the entire history of a project without downloading any of its
checkpoints.

[Installation](#installation) ·
[Getting started](#getting-started) ·
[Experiments](#experiments) ·
[Remotes](#remotes) ·
[How it works](#how-it-works) ·
[Benchmarks](#benchmarks)

## Installation

baros runs on Linux and macOS and ships as a single executable. Build the
latest release from source with Cargo (Rust 1.89 or newer):

```sh
cargo install --locked --git https://github.com/cortad/baros --tag v0.2.2
```

To build the newest, unreleased code on `main` instead:

```sh
cargo install --locked --git https://github.com/cortad/baros
```

Prebuilt binaries are available with [each release](https://github.com/cortad/baros/releases).
The Linux binaries need glibc 2.34 or newer.

Each archive comes with a `.sha256` file. Check the download against it
before unpacking.

```sh
sha256sum -c baros-<tag>-<target>.tar.gz.sha256
```

On macOS, use `shasum -a 256 -c` instead.

## Getting started

If you're familiar with `git`, you already know most of the commands.

To start tracking an existing project, run the following in its root
directory.

```sh
baros init
baros add train.py data
baros status
baros commit -m "Add training script and dataset"
```

baros records the author of each commit as `user.name` and `user.email` from
`baros config`, or from git's configuration if those are not set, or else your
login name with no email address, and baros says so when it does. The author
is not verified. To choose them, set them once in each repository after
`baros init`. See [Author information](#author-information).

```sh
baros config user.name "Your Name"
baros config user.email you@example.com
```

You can create a branch to try a different way of preparing the data.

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

For each file that changed, `baros diff` also reports how many bytes are
new. This is particularly useful when the file is a large dataset or a set
of weights. `diff` hashes the files in the working tree without storing
anything.

To bring the change back into `main`, switch to it and merge `normalize`.

```sh
baros switch main
baros merge normalize
```

You can now delete the branch.

```sh
baros branch -d normalize
```

`baros branch -d` prints the commit the branch pointed to and the command
to recreate it.

A few other conveniences carry over from `git`.

- `baros status -s` gives a short listing of changes.
- `baros log -n 5` shows the last five commits.
- `baros log -- models/extractor.bin` shows only the commits that changed
  that file, such as one model among several kept in the same
  repository. A directory works too.
- `baros checkout` accepts a branch name, a commit, or a run ID.
- `baros tag -d <name>` deletes a tag.
- `baros -C path/to/project status` runs `status` in another directory.
  `-C` works with every command, including the command `baros run` starts.
- `.barosignore` uses the same syntax as `.gitignore`. The `.baros`
  directory is always ignored, and so is `.git`, whether it is a
  directory or the file git leaves in a worktree or a submodule.

If you pipe the output of a command to a program that stops reading early,
as in `baros log | head`, baros exits quietly. A `baros run` whose output
is cut short this way still writes its record.

For the full list of commands, see `baros --help`.

### Working on several branches at once

`baros worktree add` checks out a branch in a directory of its own. The
working trees of a repository share its history, runs, and remotes. Each
has its own `HEAD`, index, and files, so several people or agents can work
on their own branches at the same time.

```sh
baros worktree add ../wider -b wider
cd ../wider
```

With `-b`, the branch is new and starts at `HEAD`, or at a revision given
after the path. Without `-b`, `baros worktree add <path> <branch>` checks
out an existing branch, and any other revision is checked out with `HEAD`
detached. With neither, baros checks out the branch named after the
directory, and creates it at `HEAD` if it doesn't exist.

A branch can be checked out in only one working tree at a time. If you
try to switch to a branch or delete one that another working tree has
checked out, baros names that working tree.

`baros worktree list` shows each working tree with the commit and branch
it has checked out. `baros worktree remove <path>` deletes the files of a
working tree and forgets it. Its branch and its runs stay. Unless you pass
`--force`, it refuses while the working tree has uncommitted changes or
any file baros doesn't track, including ignored files.

In [examples/agents](examples/agents/run.sh), four agents train the same
model at once, each on a branch of its own, and the run with the lowest
loss is merged into `main`. To try it, put `baros` and `python3` on your
`PATH` and run `sh examples/agents/run.sh`.

If you move a working tree, the next baros command you run in it records
where it is now. If you move the main working tree, the trees added to it
stop working until it is back where it was.

If a working tree sits inside another one, the outer one leaves it out of
`status` and `add`. The same goes for any directory that holds a
repository of its own.

### Switching branches and restoring files

`baros switch` and `baros checkout` refuse to proceed if there are
uncommitted changes to tracked files. The exception is `baros switch -c`,
which starts the new branch at the current commit and keeps your changes
as they are. Both commands also refuse to overwrite a file the index
doesn't track, even if it's ignored. If the file already has exactly the
contents and the executable bit being checked out, baros leaves it in
place and starts tracking it.

The same checks apply to `baros pull` and `baros merge`. Commit your
changes first and move any untracked files that would be overwritten.

Both `switch` and `checkout` accept `--force`. This discards changes to
tracked files and replaces any untracked files in the way.

If a checkout would have to replace a directory containing files the new
version doesn't track, baros leaves the directory in place, even with
`--force`, and asks you to move it aside.

To discard local changes on `main` and restore the working tree to its
latest commit, run the following.

```sh
baros switch --force main
```

If a checkout stops partway through, repeat it with `--force` to finish
it. If a pull or merge stops while updating the working tree, you can
restore the files to the state recorded on the branch.

```console
$ baros switch --force <branch>
```

### Symbolic links

If you move a dataset to a larger disk and put a symbolic link to its
directory in the working tree, baros reads the files it already tracks
there through the link as usual. It does not follow the link to find
new files.

baros never writes or deletes files through a symbolic link. A checkout
that would do so stops before changing any files, even with `--force`.
The error message tells you which link to replace with the directory
it points to.

### Author information

baros reads your name and email address from `BAROS_AUTHOR_NAME` and
`BAROS_AUTHOR_EMAIL`, falling back to `user.name` and `user.email` in the
repository's configuration, then to your `git` configuration, and then to
your login name with no email address. When it uses your login name,
`commit`, `merge`, `pull` and `run` print a line on stderr naming it, with
the commands to set your own, before writing anything that carries it.
`run` prints it before its command starts.

The email address always comes from the same place as the name, so
`BAROS_AUTHOR_EMAIL` is read only when `BAROS_AUTHOR_NAME` is set.

## Experiments

`baros run` takes an arbitrary command and keeps a record of its execution.

For example, suppose you want to try two learning rates with a script that
writes its outputs to `checkpoints/`.

```sh
baros run -m "Baseline" -p lr=3e-4 -o checkpoints -- python train.py --lr 3e-4
baros run -m "Lower learning rate" -p lr=1e-4 -o checkpoints -- python train.py --lr 1e-4
```

Everything after `--` is the command to execute. Here, `--lr` sets the
learning rate in the training script and `-p` records it as a parameter
of the experiment.

For each run, baros keeps a record of the following.

- The current commit and a snapshot of all tracked files, including
  uncommitted changes.
- The command line, message, parameters, and metrics.
- The author's name and email address and the name of the host.
- The start and end times and the exit code or signal.
- A commit containing the outputs specified with `-o`, if any were kept.

The output commit leaves the current branch where it was. You can run the
same experiment several times, writing to the same directory each time,
and check out the outputs of any of those runs later.

baros records failed and interrupted runs as well. The exit code of the
command passes through to the caller.

### What gets shared

When you push, the remote receives every run it doesn't have yet. Each
run brings its record (command line, message, parameters, metrics,
author, and host name), the tracked files as they were when it started,
and any outputs it kept.

Tracked files whose content differs from the commit the run started from
are the run's uncommitted edits. A push keeps their content on the
machine the run was made on. Someone who fetches the run sees its
record and can compare it with other runs and versions; `compare` shows
a large edited file's size and where its edits stayed. Checking the run
out or merging it needs the edits, and so does a diff of an edited file
of 256 KiB or more. Without them, the command fails with a message that
names the run, the files, the machine they stayed on, and who can send
them.

To share the edits of one run, name it:

```sh
baros push --with-edits <run>
```

Repeat `--with-edits` to name several runs. It works for runs the remote
already has, and sends only edits this repository holds. After every
push, baros lists the runs whose edits it kept and the runs whose edits it
sent, with the paths of the files. A run you fetched without its edits is
listed with the machine they stayed on, since no push of yours can send
them.

A tag or branch at a run's outputs, a commit made on top of them, or a
run started from them would send the edits along with the rest of the
outputs commit. In that case the push stops and names each such run, its
files and the tag, branch or run that reaches them, with one command that
names them all. Check the files, then run that command, or delete the
tag or run, or push another branch. The run is what lets a push see that
the outputs commit holds edits, so `baros runs --delete` keeps a run with
uncommitted edits while a tag, a branch, another run or a working tree's
detached HEAD reaches its outputs, even after `--with-edits` sent them to
one remote. Delete that tag, branch or run, or check out a branch in that
working tree, first.

The remote still receives the name, size and content hash of each edited
file. Anyone who can read the remote can test guesses against the hash,
so a short or guessable value, such as a password, a short key or a
flag, can be recovered from it. A long random token can't. Keep
credentials in the environment rather than in tracked files.

Versions of baros before 0.2.2 sent uncommitted edits in full. Runs
pushed with those versions carry their edits on the remote, and no
command removes them. If one of them held a credential, revoke it.

Before writing the record, baros replaces the values of arguments and
parameters whose names indicate credentials with `***`. It also masks
values that have the form of a known access token, wherever they appear.
The command itself receives its original arguments.

The `-m` message of a run is prose, where a word such as `token` names
no credential, so baros masks only values in it that have the form of a
known access token. baros stores file contents as they are, so a
credential in a committed file, or in an output the run kept, reaches
the remote as it is.

A secret with neither a name nor a known shape, such as a bare password
argument, is kept as given. Pass such secrets through the environment,
which baros leaves out of the record.

For example, the following arguments appear in the run record as shown.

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

baros splits each name into words at punctuation and changes in case,
ignores trailing digits, and compares the words without regard to case.
It masks the value if any word ends in `token`, `key`, `secret`,
`password`, `passwd`, `passphrase`, `credential`, `credentials`, `auth`,
`authorization`, `sig`, `signature`, or `cookie`. It also masks values
whose names end in the word `pass`, `pwd`, or `pat`.

An exception applies when the last word is `id`, `ids`, `file`, `path`,
`dir`, `cache`, `heads`, `len`, `length`, `limit`, `size`, or `count`.

For example, `--auth-header` has its value masked, while `max_tokens`,
`tokenizer`, `pad_token_id`, `num_key_value_heads`, and `--no-token-cache`
keep theirs.

The same rules apply to several ways of passing values on the command
line.

- `--flag value` and `--flag=value`. With a separate argument, baros
  masks the next argument unless it is another `--long` flag.
- `NAME=value`, `Name: value`, and `Name:value`, including those inside
  a flag's value or a JSON argument.
- Commands passed to `sh -c`. baros reads the command line one word at
  a time, keeping quoted values together and preserving every byte
  outside the masked values.

If a value contains spaces, baros masks it through the end of the value.
If a command passed to `sh -c` has an unclosed quote and names a
credential anywhere on the command line, baros records the entire
command line as `***`.

There are a few other cases baros recognizes.

- Access tokens with well-known forms, including those beginning with
  `hf_`, `ghp_`, `github_pat_`, `sk-`, and `AKIA`. baros recognizes these
  even when the argument has no name.
- Cookies passed as `-b name=value`.
- `-u`, `--user`, and `--proxy-user` arguments of the form
  `user:password`. baros masks the entire password, including any spaces,
  whether the argument is separate or attached to the flag. If the
  username in an attached argument contains a space, baros masks
  everything after the flag.
- URLs containing a username and password. baros masks both, even if the
  password contains an unescaped `/` or `#`.

After a run, baros prints the names it masked, without their values.

```text
masked in the record: --hf-token, param api_key
```

### Recording metrics

From within a run, you can record a metric with `baros metric`.

```sh
baros metric loss 0.31 --step 100
```

Alternatively, append a line of the form `name value [step]` to the file
named by the `BAROS_METRICS` environment variable.

```sh
echo "loss 0.31 100" >> "$BAROS_METRICS"
```

For example, the following works inside a Python training loop.

```python
import os

with open(os.environ["BAROS_METRICS"], "a") as metrics:
    print("loss", loss, step, file=metrics)
```

Any language that can append to a file can report metrics this way.
baros keeps both the last value of each metric and the full series.

If any lines in `$BAROS_METRICS` could not be read, `baros run` prints
a warning.

### Comparing runs

`baros runs` lists experiments in reverse chronological order, along with
their outcome, duration, and a few of their metrics. It shows the last
20 unless you pass `-n`. Pass a revision to restrict the listing to runs
on that revision.

```sh
baros runs
baros runs main
```

To rank runs by a metric, pass `--sort` with its name. Each run is ranked
by the last value it reported. The smallest value comes first, or the
largest if the name starts with `-`. Runs that didn't report the metric
come last, and if no run reported it, baros says so.

```sh
baros runs --sort loss -n 5
baros runs --sort=-eval/accuracy
```

Use the run IDs from the listing to inspect a run or compare several
of them side by side.

```console
$ baros show <run>
$ baros compare <baseline> <trial>
```

`baros compare` accepts two or more runs or revisions. The first column
serves as the reference for the others.

For each run, the comparison includes the version, message, author, host,
duration, outcome, and parameters. For each metric, it shows the value,
the difference from the reference, and the relative change.

The comparison also lists up to 20 of the files that differ from the
reference, with a count of the rest. For a file large enough to be
stored as several chunks, it shows how much is shared with the
reference. If two runs used different copies of the training data,
you'll see that alongside the difference in their results.

To check out a run, pass its ID to `checkout`.

```console
$ baros checkout <run>
```

If the run kept any outputs, this restores them. You can do this
immediately after a run, while its outputs are still on disk. If an
untracked file already has the contents being checked out, baros leaves
it in place and starts tracking it.

Otherwise, baros restores the files as they were when the run started,
including any uncommitted edits. `HEAD` is detached at the commit the
run started from, and the edits appear in `baros status` as changes to
be committed.

To bring a run into the current branch, merge it. `baros merge <run>`
merges the commit that holds its outputs, or the version it ran on if it
kept none.

```console
$ baros merge <run>
```

To delete one or more runs from the current repository, use `-d`.

```console
$ baros runs -d <run>...
```

If you've already pushed a run, its copy on the remote stays there.
The next fetch brings it back.

## Remotes

A remote can be a directory on a local disk, a shared filesystem on a
cluster, a mounted network volume, or an S3-compatible object store.

For example, to share a repository with other users of a cluster, add a
directory they have access to and push to it.

```sh
baros remote add origin /shared/experiments
baros push
```

Anyone with access to that directory can clone the repository.

```sh
baros clone /shared/experiments
```

`baros remote add` converts the directory path to an absolute path,
creates the directory if it doesn't exist, and writes a small marker
there before saving the remote.

A remote holds every object whole. Chunks that your repository keeps as
deltas (see [How it works](#how-it-works)) are decoded before they are
uploaded, and `fetch` and `clone` store what they download whole. A
remote takes as much space for a series of checkpoints as the chunks of
every version you push.

For an object store, use an `s3://` URL in place of the directory.

```sh
baros remote add origin s3://bucket/experiments
baros push
```

Before writing the marker to a bucket, `baros remote add` checks that
the store rejects a second create-only write to the same object and
an update carrying a stale ETag. baros relies on both operations to
update references safely when several writers share a remote.

The credentials for a bucket remote need `s3:ListBucket` on the bucket,
since push and fetch list keys, and `s3:GetObject`, `s3:PutObject`, and
`s3:DeleteObject` on its objects. Only `baros remote add` deletes,
removing the object its check writes.

Every other command that reaches a remote requires the marker to be
present. If you mistype a directory path or bucket prefix when cloning a
repository, for example, baros reports an error instead of treating it
as an empty repository.

Use `baros remote add` and `baros remote remove` to change remotes.
`baros config` refuses to set `remote.*` keys.

### S3 configuration

baros looks for the region in the following order.

1. `AWS_REGION`
2. `AWS_DEFAULT_REGION`
3. The active profile's `region` setting in `~/.aws/config`
4. `us-east-1`

If the bucket is in another region, baros reports which region to set.

baros looks for credentials in the following order. The active profile
is `AWS_PROFILE`, or `default`.

1. `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, along with
   `AWS_SESSION_TOKEN` if present
2. The active profile's keys in `~/.aws/credentials`
3. The active profile's `credential_process`
4. The active profile's IAM Identity Center login, through its
   `sso_session` or `sso_start_url`, after `aws sso login`
5. `AWS_WEB_IDENTITY_TOKEN_FILE` with `AWS_ROLE_ARN`, only when the
   bucket's endpoint is a host under `amazonaws.com` or
   `amazonaws.com.cn`. This is how an EKS pod gets its service account's role, so baros
   prints the `AWS_ROLE_ARN` it signs as on stderr.

A key pair is used only when both keys are set. With one alone, baros
goes on to the next source. baros reads a profile's keys from
`~/.aws/credentials` only, not from `~/.aws/config`.

If none of these supplies keys, baros stops with `no S3 credentials`.
It never uses container credentials or an EC2 instance role, so on ECS,
EKS with Pod Identity or an EC2 instance, give it keys in one of the
ways above.

Temporary keys are renewed 5 minutes before they expire, so a long push
outlives them. A `credential_process` helper can ask for a second factor
on the terminal.

For an Identity Center login, baros reads the token that `aws sso login`
caches but does not renew it. When the login expires, run `aws sso login`
again.

baros refuses an `AWS_PROFILE` that neither file has, and a profile
that gets its keys through `role_arn`, `credential_source` or
`web_identity_token_file`. It does not read the login that `aws login`
caches. For these profiles, have the AWS CLI hand over the keys through
a profile of its own, and point `AWS_PROFILE` at it:

```ini
[profile baros]
credential_process = aws configure export-credentials --profile your-profile --format process
```

Set `AWS_ENDPOINT_URL_S3` to the endpoint of your object store to use
R2, MinIO, or another S3-compatible service. Bucket names containing
dots require this setting on AWS as well.

Endpoints must use HTTPS unless they're on the local machine.

### Working on several machines

You can keep a clone on your laptop and another on a machine you rent
for training. After a training job finishes, run `baros push` on the
training machine. Back on your laptop, fetch the new runs.

```sh
baros fetch
baros runs
```

You can now inspect the runs and compare their results. `fetch` downloads
commits, trees, lists of chunks, and run records. The contents of the files
stay on the remote until a checkout or a push to another remote needs
them.

To check out a run on your laptop that ran on uncommitted edits, first
send those edits from the training machine with
`baros push --with-edits <run>`.

`clone` is equivalent to initializing a repository, fetching its history,
and checking out `main`, or the first branch if the remote has no `main`.

If the name of a remote reference differs from another only in case,
or if one name is nested under the other, `fetch` skips the conflicting
reference and prints a warning naming the other one. For example,
`trial` conflicts with both `Trial` and `trial/one`.

`pull` stops if `fetch` skipped the reference for the branch it brings in:
the one named after the remote, or else the current branch.
`clone` fails if it skipped the remote's `main`.

You can also fetch from one remote and push to another without checking
out every version in between. If the destination is missing chunks that
your repository has left on other remotes, baros fetches them from
those remotes, keeps a local copy, and tells you how many it downloaded.
The destination receives the complete contents of the files in
the history you push, except the uncommitted edits of runs, which follow
the rules in [What gets shared](#what-gets-shared).

### Concurrent pushes

Several people or agents can work in their own clones and push to the
same remote. Each run has its own reference, so two runs of the same
commit can be pushed independently.

`push` uploads only the objects the remote is missing, transferring up
to 32 at a time. It also sends any missing runs and tags. Before updating
a branch, baros checks that every commit on the remote's branch is
already in the history you're pushing. If someone else has updated the
branch in the meantime, baros asks you to pull.

```sh
baros pull
baros push
```

`baros pull origin` brings the current branch's namesake on `origin` into
it, and `baros pull origin main` brings in `origin`'s `main` instead.

Both `pull` and `merge` fast-forward when possible. Otherwise, baros
merges the two histories file by file and creates a merge commit. A file
changed on only one side takes that side's version. If both sides changed
a file in different ways, the merge stops.

You can resolve such conflicts by choosing which side's files to keep
with `--prefer ours` or `--prefer theirs`.

On one machine, each agent can work in a working tree of its own (see
[Working on several branches at once](#working-on-several-branches-at-once)).
Agents can also share one working tree. `add`, `checkout`, `diff`
against the working tree, and the snapshot `baros run` takes of the
tracked files hold a lock on the working tree for as long as they run,
so they run one at a time. A second command says it is waiting and
waits for as long as the first takes. Updates to the index,
`HEAD`, and references are serialized under a separate lock, held
only while they are written.

## How it works

baros splits files into chunks whose boundaries are determined by their
contents. If you insert a few bytes near the beginning of a large file,
the boundaries further down the file can fall in the same places in the
original data, even though their offsets have changed.

![How baros stores versions](docs/how-it-works.svg)

The two versions of the checkpoint above share all but one of their
chunks. Only the new chunk needs to be stored. The same applies to
identical chunks found in different files.

baros uses a gear hash in the style of FastCDC, with a minimum chunk size
of 256 KiB, an average of 1 MiB, and a maximum of 4 MiB.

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
0.3.0 has stored a delta in a repository, 0.2.x reports those chunks as
missing, and `baros fetch` cannot bring back a version that was never
pushed. To go back to 0.2.x, push from 0.3.0 first: a remote receives
every chunk whole.

Chunks, trees, commits, and run records are immutable objects, each stored
once under its BLAKE3 hash. Objects are written using an atomic rename
and checked against their hash whenever they're read. baros flushes
objects to disk before writing any reference, `HEAD`, or index entry
that names them.

`baros fsck` checks a whole repository. It reads every object that a
detached `HEAD`, a branch, tag, run, or remote-tracking branch reaches,
and every object the index names, and checks each one against its hash
once, using every core. A chunk kept as a delta is decoded against its
base, whose chunks are read and checked too, even when the version they
belong to was only added and never committed. It prints each problem
with the reference that reaches it and the file it belongs to, and
exits with a non-zero status if it finds one.

Plain `baros fsck` does not ask the remote. A chunk that is not stored
here is reported on its own line, and not as a problem, only when a
remote is configured, a remote-tracking branch, tag, or run reaches it,
and the index does not name it, since a fetch brings those in without
their chunks. Any other chunk that is not here is missing, such as one
of a commit that was never pushed. `baros fsck --full` counts every
chunk that is not here as missing.

The index caches the size, modification time, change time, and inode of
each file. This lets `status` and `add` skip reading the contents of
unchanged files.

For directory remotes, branch updates take a lock on the remote. For
object stores, they use an `If-Match` conditional write. Trees received
from a remote are checked to ensure that every path stays within the
working tree.

baros rejects control characters in names, author fields, host names,
parameters, and messages. This prevents another writer from embedding
terminal control sequences in the output of a command.

## Benchmarks

How long does it take to commit a checkpoint, change a few bytes in it,
and check out the previous version? How much space does the second
version take?

The [benchmark](benches/commands.rs) measures these operations on a
1.0 GiB checkpoint. It also measures the time to add and commit 10000
small files and to run `status` when nothing has changed. Each tool
performs the same tasks in a fresh directory of its own.

These results are from [run 53122119811](https://github.com/cortad/baros/actions/runs/53122119811)
of the [Bench workflow](.github/workflows/bench.yml) on a GitHub Actions
`ubuntu-24.04` runner with 2 CPUs (Intel Xeon 6973P-C) and 7 GiB of
memory, using baros 0.1.0, git 2.56.1, git-lfs 3.8.1, and DVC 3.68.0.

Every cell is the median of three repetitions. For the two rows that
measure the first commit, each repetition starts with a new repository.
For checkout, the benchmark alternates between the two versions of the
checkpoint so that each repetition replaces the file.

| | baros | git | git with LFS | DVC |
|---|---:|---:|---:|---:|
| add and commit a 1.0 GiB checkpoint | 12.24 s | 25.57 s | 4.48 s | 15.61 s |
| status with nothing changed | 1 ms | 1 ms | 1 ms | 270 ms |
| add and commit after a 4 KiB edit | 935 ms | 27.54 s | 7.69 s | 15.09 s |
| bytes stored for that edit | 1.1 MiB | 1.0 GiB | 1.0 GiB | 1.0 GiB |
| check out the previous version | 9.48 s | 7.31 s | 8.34 s | 3.84 s |
| add and commit 10000 files of 4 KiB | 4.77 s | 1.27 s | 1.23 s | 1.79 s |
| status across 10000 unchanged files | 39 ms | 10 ms | 11 ms | 486 ms |

After the 4 KiB edit, baros reused the unchanged chunks of the
checkpoint. Adding and committing the change took 935 ms and stored
1.1 MiB. Each of the other tools stored another 1.0 GiB.

On the first commit of the checkpoint, baros was slower than git with
LFS. Adding and committing 10000 small files took about four times as
long with baros as with git. baros waits for every chunk it stores to
reach disk before a commit can refer to it. This costs the most when
adding a large file for the first time or adding many small files.
git with LFS skips that wait.

baros was the slowest at checkout in this run, taking 9.48 s. DVC was
the fastest at 3.84 s, and git and git with LFS took 7.31 s and 8.34 s.
Even though only 4 KiB changed, baros reconstructs the entire file from
its chunks. On ext4, the new version of the file is written out to disk
before checkout finishes.

Across 10000 unchanged files, `baros status` took 39 ms, compared with
10 ms for git and 11 ms for git with LFS.

To rerun the benchmark on GitHub Actions, use the GitHub CLI.

```sh
gh workflow run bench.yml -R cortad/baros -f megabytes=1024
```

The job summary lists the runner, the versions of each tool, and the
results in the table above.

To run it locally, install git, git-lfs, and DVC, then run the following
from the root of the baros repository.

```sh
BAROS_BENCH_MB=1024 cargo bench --bench commands
```

### A training run's checkpoints

How much space does a series of checkpoints from one training run take,
when every weight changes from one checkpoint to the next?

The [checkpoint benchmark](benches/checkpoints/main.rs) trains a GPT of
1.3M parameters (4 layers, 160 dimensions, 4 heads, context 64) from
scratch on the bytes of baros's own sources. It uses AdamW and the
learning rate schedule nanoGPT uses for a small character-level model.
It saves a checkpoint every 100 steps for 1000 steps, in two forms:
safetensors with the weights, and a PyTorch file with the weights and
the optimizer state, in the zip layout `torch.save` uses. The PyTorch
files have not yet been loaded with `torch.load`. Each tool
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

## Name

The name *baros* comes from the Greek βάρος, meaning weight.

## License

baros is dual-licensed under the MIT License or the Apache License,
Version 2.0, at your option.