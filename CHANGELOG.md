# Changelog

Notable changes to baros, newest first. Versions follow [Semantic Versioning](https://semver.org).

## 0.1.0

### Added

- Git's commands for models and data: `init`, `add`, `status`, `commit`, `log`, `show`, `diff`, `branch`, `switch`, `checkout`, `tag`, `merge` and `config`.
- `baros run` records a command with its version, parameters, metrics, outputs and outcome, under a ref of its own, so many runs can write to one history at once. Credentials in the recorded command line are masked.
- `baros metric` records a value from inside a run, `baros runs` lists and deletes runs, and `baros compare` puts runs or versions side by side.
- Remotes on a directory, such as a cluster filesystem or a network volume, or on an S3-compatible bucket as `s3://bucket/prefix`, with `remote`, `push`, `fetch`, `pull` and `clone`. A fetch leaves file contents on the remote until a checkout needs them.
- Content-defined chunking: files are split into chunks of about 1 MiB and stored by BLAKE3 hash, so a checkpoint that shares most of its bytes with the last one stores only what changed.
- Prebuilt binaries for Linux and macOS on x86_64 and aarch64.
