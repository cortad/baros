# Contributing to baros

Small fixes are welcome. If you're planning a larger change, open an
issue first so we can talk through how it should work.

For security issues, see [SECURITY.md](SECURITY.md).

## Build

You'll need Rust 1.89 or newer. baros uses the 2024 edition.

```sh
git clone https://github.com/cortad/baros.git
cd baros
cargo build
```

The executable is at `target/debug/baros`.

```sh
./target/debug/baros --help
```

## Test

Run these before opening a pull request.

```sh
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo clippy --locked --manifest-path fuzz/Cargo.toml -- -D warnings
cargo test --locked
```

With Python 3 installed, the test suite also runs the
[four-agent example](examples/agents/run.sh) and the tests of the
Python package in [python/](python/). To run those alone:

```sh
python3 -I python/tests/test_log.py
```

CI runs the tests on Ubuntu and macOS and checks that baros still
builds with Rust 1.89. It also runs cargo-deny, cargo-audit and the
test suite under AddressSanitizer.

The chunker, object, ID and credential masking tests run under Miri.
Fuzz targets live in [fuzz/](fuzz/).

You can find the exact commands in the [CI workflows](.github/workflows).

## Benchmarks

If you're changing performance, include measurements from before
and after the change on the same machine.

```sh
cargo bench --bench commands
cargo bench --bench workloads
cargo bench --bench checkpoints
```

The benchmarks include Git, Git LFS and DVC when they're installed.

## Open a pull request

Fork the repository and make your change on a branch. Open a pull
request against `main`.

- Keep the change focused on one problem.
- For a bug fix, add a test that fails without the fix.
- Update the documentation if a command or its behavior changes.
- For user-visible changes, add a line under `Unreleased` in
  [CHANGELOG.md](CHANGELOG.md).

Tell us what changed, why and how you tested it. A small example
is often enough.

## License

Contributions are licensed under the [MIT License](LICENSE-MIT)
or the [Apache License, Version 2.0](LICENSE-APACHE), at the user's
option.
