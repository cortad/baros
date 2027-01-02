# Changelog

Notable changes to baros, newest first. Versions follow [Semantic Versioning](https://semver.org).

## Unreleased

### Upgrading

- A run linked to W&B or MLflow has a `link` field that baros 0.3.0 and earlier cannot read. Once such a run is pushed, a fetch or clone with 0.3.0 from that remote fails, so upgrade every clone before anyone pushes one.

### Added

- `baros run --wandb <entity/project>` links the run to a W&B run. It sets `WANDB_ENTITY`, `WANDB_PROJECT` and `WANDB_RUN_ID` for the command, with the baros run's id, or the id a sweep agent already set.
- `baros run --mlflow <experiment>` opens an MLflow run in that experiment before the command starts and sets `MLFLOW_RUN_ID` and `MLFLOW_EXPERIMENT_ID`, so the script's `mlflow.start_run()` continues it.
- The run records the tracker run's id and page address, without any credentials from `MLFLOW_TRACKING_URI` or `WANDB_BASE_URL`, and `baros show` prints them.
- When the command ends, the metrics reported to baros are sent to the tracker run as `baros/<name>` against `baros/step`, with how the command ended and the baros run id. This uses the tracker's own client through the `python3` on PATH; baros has no new dependencies. Without `wandb`, the link is recorded and a warning says the metrics were not sent. `--mlflow` refuses to start the command without `mlflow`. A tracker that fails prints a warning, and the run and its exit code are kept.
- Measured on a Mac with this change on top of a47deba, release build, against stand-in clients that only write their calls to a file, median of 11: `baros run -- true` took 17.2 ms, 59.2 ms with `--wandb` and 100.2 ms with `--mlflow`. A run reporting 20,000 values took 60.7 ms, 237.1 ms with `--wandb` and 174.8 ms with `--mlflow`. Importing the real clients and reaching their servers adds to this and is not measured.

## 0.3.0

### Upgrading

- This release changes the repository format. Once 0.3.0 has stored a chunk as a delta, baros 0.2.x reports that chunk as missing, and a checkout cannot bring back a version that was never pushed. To go back to 0.2.x, first push every branch you want to keep from 0.3.0: a remote receives every chunk whole. A push does not send runs' uncommitted edits, so 0.2.x cannot read those 0.3.0 stored as deltas. Keep 0.3.0 in a repository whose runs' edits you still need; sending them with `--with-edits` publishes them.
- Remotes keep the 0.2.x format. 0.3.0 decodes every delta before it uploads it and stores whole what it fetches, so clones on 0.2.2 and 0.3.0 can share a remote.
- To keep a repository readable by 0.2.x, run `baros config core.deltas false` in it before 0.3.0 stores anything there. It stops new deltas and leaves the ones already stored as they are.
- If a `baros push --with-edits` with 0.2.2 ever failed, for example with "run `baros pull` first", the edits it named may already be on the remote, and the next plain push of that run publishes them. Revoke any credentials they contained.
- From 0.2.1 or earlier, the 0.2.2 notes below apply as well.

### Added

- A new version of a file of 256 KiB or more is stored as deltas against the previous version of the same path, when the delta takes at most 7/8 of the chunk. Each new chunk is XORed with the previous version's bytes at the same offset, split into four byte planes and compressed with zstd. Each delta is decoded and checked against the chunk's id before it is kept, and the chunk is stored whole if they differ. Reading a chunk decodes at most 16 deltas and checks the result against the chunk's id. Remotes still receive and store every object whole.
- `baros config core.deltas false` stores every version whole.
- A small edit to a large file now stores little more than the edit. In `cargo bench --bench commands` with a 64 MiB checkpoint, measured at 1e77b46 on a Mac, a 4 KiB edit stored 8 KiB instead of 1.4 MiB with 0.2.2.
- `benches/checkpoints` trains a small GPT from scratch, saves a checkpoint every 100 steps as safetensors and as a PyTorch file, and measures what baros and git store for the series, plus git with LFS and DVC where they are installed, and how long commits and checkouts take. In one run on a Mac at 1e77b46, ten checkpoints took 41.8 MiB instead of 49.2 MiB with 0.2.2 as safetensors, and 128.2 MiB instead of 148.0 MiB as PyTorch files with Adam's state. git stored 45.8 MiB and 136.1 MiB. git with LFS and DVC were not installed there and are not measured yet. `BAROS_BENCH_SERIES=<dir>` keeps the checkpoints.

### Changed

- Adding a new version of such a file takes longer, and so does checking one out. In the same run, a commit took 77 ms instead of 36 ms for safetensors and 177 ms instead of 66 ms for PyTorch files, and a checkout took 39 ms instead of 26 ms and 64 ms instead of 35 ms. Peak memory when adding a large checkpoint on a many-core machine is not measured yet.

### Fixed

- A push checks that the remote's branch can move before it sends anything. Before, a push refused with "run `baros pull` first" had already sent the contents of the runs' edits named with `--with-edits`, and the next plain push published them. If a push fails after sending, the objects it created are deleted again, except those a ref it already wrote points to. On a bucket this needs `s3:DeleteObject`, and a bucket with versioning keeps a noncurrent version of each.
- A checkout refuses a file stored in one chunk whose size differs from its tree entry, as it already did for a file in more than one chunk, and leaves nothing behind. Before, it wrote the file, and `show`, `diff` and `status` then disagreed with it.

## 0.2.2

### Upgrading

- Upgrade every clone to 0.2.2 before anyone pushes with it. A fetch or clone with 0.2.1 or earlier fails on a remote that holds a run pushed by 0.2.2 over an edited file stored in more than one chunk, as a file over 256 KiB can be and one over 4 MiB always is, because 0.2.2 keeps that file's chunk list off the remote.
- A clone on 0.2.1 or earlier still sends its runs' uncommitted edits in full when it pushes.
- Runs pushed with 0.2.1 or earlier carry their uncommitted edits on the remote in full, and no command removes them. If one of them held a credential, revoke it.

### Changed

- A push no longer sends the content of a run's uncommitted edits, the tracked files that differ from the commit the run started from. It stays on the machine the run was made on unless the run is named with `baros push --with-edits <run>`, which can be repeated and works for runs the remote already has. The remote still receives each edited file's name, size and content hash, and a short or guessable value can be recovered from the hash, so keep credentials in the environment.
- After every push, baros lists the runs whose edits it kept and the runs whose edits it sent, with the paths of the files.
- A push stops when a tag, branch or run it would send reaches the outputs of a run whose edits the remote lacks, since those outputs hold the edits. It names each such run, its files and what reaches it, with one command that names them all.
- `baros runs --delete` keeps a run with uncommitted edits while a tag, branch, other run or a working tree's detached HEAD reaches its outputs.
- A command that needs edits that stayed on another machine, such as checking out, switching to or merging the run, fails with a message that names the run, the files, the machine they stayed on and who can send them. `compare` works without them and shows a large edited file's size and where its edits stayed.

### Development

- `cargo bench --bench workloads` stores and times baros, git, git with LFS and DVC on many fine-tunes of one base model, a growing dataset, and the checkpoints of a real training run, full and with most layers frozen. The Bench workflow can measure a build from a commit or tag on `main` beside the current one.
- CI checks the licenses, sources and advisories of dependencies with cargo-deny and cargo-audit, runs the tests under AddressSanitizer, and runs the chunker, object, id and masking tests under Miri, on every pull request, on `main` and weekly.

## 0.2.1

### Added

- A bucket remote finds its keys in the order the AWS tools use: static keys in the environment, then the active profile's static keys in `~/.aws/credentials`, `credential_process` and IAM Identity Center login, and last a web identity token with `AWS_ROLE_ARN`. The web identity is used only for endpoints under `amazonaws.com` or `amazonaws.com.cn`, and baros names the role on stderr. Container credentials and the EC2 instance role are never used. Temporary keys are renewed 5 minutes before they expire, so a long push outlives them.
- `baros pull <remote> <branch>` brings in the remote's branch of that name. Left out, `pull` still brings in the current branch's namesake.

### Changed

- A profile that gets its keys through `role_arn`, `credential_source` or `web_identity_token_file` is refused, with the `aws configure export-credentials` command that makes it usable. Before, baros signed with the profile's static keys, if it had any.
- An `AWS_PROFILE` that neither `~/.aws/config` nor `~/.aws/credentials` has is refused by name.
- When neither baros nor git knows your name, a commit records your login name with no email address, and `commit`, `merge`, `pull` and `run` say so on stderr with the commands to set your own. Before, the commit stopped.
- A checkout writes a large chunked file, such as a checkpoint, on several cores instead of one. Where the disk is the limit it is no faster.

### Fixed

- `worktree add` refuses a path that leads into the repository's own `.baros`, including through a `..` after a directory that does not exist yet, and a path through a link to nothing. A refused add creates nothing.
- When `worktree add -b` leaves an unfinished tree, the error says the branch stays and gives the command that tries again once the tree is removed.
- A fetch, push or checkout refuses a chunk list that gives a length no chunker makes. A checkout stops when a list's lengths do not add up to the file's size, or a chunk is not the length its list gives, instead of writing the file from whatever chunks it has.

## 0.2.0

### Known issues

- `worktree add` does not refuse a path whose `..` leads into the repository's own `.baros`, such as `nothing/../.baros/refs/x`, and makes the working tree there. Give working tree paths without `..`, or upgrade to 0.2.1, which refuses them.

### Added

- `baros worktree add | list | remove` gives each branch a working tree of its own on one repository, so several people or agents can train at once. The trees share objects, refs, runs, remotes and configuration; a branch is checked out in one tree at a time.
- `baros runs --sort <metric>` ranks runs, smallest first or largest first with a leading `-`, and `-n 1` gives the best one.
- `baros log -- <path>` follows one file or directory through the history.
- `examples/agents/run.sh`: four agents train a small model at once, each in its own working tree, then the best run is merged into `main`.

### Changed

- `status` is faster: it walks a tree of a thousand or more tracked files on every core, and right after a commit or checkout it no longer reads the last commit's trees.
- On Linux, adding many files is faster: baros starts writing each stored object to disk as soon as it is made. What is durable, and when, is unchanged.
- `status` and `add` leave out a directory that holds a `.baros` of its own: another repository, or a working tree placed inside this one.
- When two of a remote's branches cannot both be tracked, the warning says the fix is on the remote, and which one to remove when the other is already tracked here.
- A fetch drops a stale tracking ref that is in its way and says which ones it dropped.
- Checking out `HEAD` keeps the branch.

### Fixed

- baros refuses an object, whether fetched or read locally, that is not in the exact encoding it writes.

## 0.1.0

### Added

- Git's commands for models and data: `init`, `add`, `status`, `commit`, `log`, `show`, `diff`, `branch`, `switch`, `checkout`, `tag`, `merge` and `config`.
- `baros run` records a command with its version, parameters, metrics, outputs and outcome, under a ref of its own, so many runs can write to one history at once. Credentials in the recorded command line are masked.
- `baros metric` records a value from inside a run, `baros runs` lists and deletes runs, and `baros compare` puts runs or versions side by side.
- Remotes on a directory, such as a cluster filesystem or a network volume, or on an S3-compatible bucket as `s3://bucket/prefix`, with `remote`, `push`, `fetch`, `pull` and `clone`. A fetch leaves file contents on the remote until a checkout needs them.
- Content-defined chunking: files are split into chunks of about 1 MiB and stored by BLAKE3 hash, so a checkpoint that shares most of its bytes with the last one stores only what changed.
- Prebuilt binaries for Linux and macOS on x86_64 and aarch64.
