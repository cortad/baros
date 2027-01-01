# Changelog

Notable changes to baros, newest first. Versions follow [Semantic Versioning](https://semver.org).

## 0.2.0

### Added

- `baros worktree add | list | remove` gives each branch a working tree of its own on one repository, so several people or agents can train at once. The trees share objects, refs, runs, remotes and configuration; a branch is checked out in one tree at a time.
- `baros runs --sort <metric>` ranks runs, smallest first or largest first with a leading `-`, and `-n 1` gives the best one.
- `baros log -- <path>` follows one file or directory through the history.
- `examples/agents/run.sh`: four agents train a small model at once, each in its own working tree, then the best run is merged into `main`.

### Changed

- `status` walks the working tree on every core and is faster across many files.
- Stored objects are written to disk as soon as they are made.
- A fetch drops a stale tracking ref that is in its way and says which ones it dropped.
- Checking out `HEAD` keeps the branch.

### Fixed

- An object is decoded only from the encoding baros writes.

## 0.1.0

### Added

- Git's commands for models and data: `init`, `add`, `status`, `commit`, `log`, `show`, `diff`, `branch`, `switch`, `checkout`, `tag`, `merge` and `config`.
- `baros run` records a command with its version, parameters, metrics, outputs and outcome, under a ref of its own, so many runs can write to one history at once. Credentials in the recorded command line are masked.
- `baros metric` records a value from inside a run, `baros runs` lists and deletes runs, and `baros compare` puts runs or versions side by side.
- Remotes on a directory, such as a cluster filesystem or a network volume, or on an S3-compatible bucket as `s3://bucket/prefix`, with `remote`, `push`, `fetch`, `pull` and `clone`. A fetch leaves file contents on the remote until a checkout needs them.
- Content-defined chunking: files are split into chunks of about 1 MiB and stored by BLAKE3 hash, so a checkpoint that shares most of its bytes with the last one stores only what changed.
- Prebuilt binaries for Linux and macOS on x86_64 and aarch64.
