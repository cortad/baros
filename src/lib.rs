//! The library behind the `baros` command line. It is a library so that tests, fuzz targets
//! and benchmarks can reach the parsers and the store directly; its interface is not stable.

#[cfg(not(unix))]
compile_error!("baros runs on Linux and macOS");

pub mod chunk;
pub mod cli;
pub mod commands;
pub mod compare;
pub mod config;
pub mod fs;
pub mod history;
pub mod id;
pub mod index;
pub mod lock;
pub mod merge;
pub mod object;
pub mod output;
pub mod pool;
pub mod redact;
pub mod remote;
pub mod repo;
pub mod run;
pub mod snapshot;
pub mod store;
pub mod worktree;
