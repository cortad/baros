//! The library behind the `baros` command line. It is a library so that tests and fuzz targets
//! can reach the parsers directly; its interface is not stable. A module is public only once
//! something outside the crate uses it, so the rest keeps the dead-code checks of a binary.

#[cfg(not(unix))]
compile_error!("baros runs on Linux and macOS");

pub mod chunk;
pub mod cli;
pub mod commands;
mod compare;
mod config;
pub mod delta;
mod edits;
mod fs;
mod gc;
mod history;
pub mod id;
mod index;
mod links;
mod lock;
mod merge;
pub mod object;
mod output;
mod pool;
pub mod redact;
mod remote;
mod repo;
mod run;
mod snapshot;
mod store;
mod worktree;
