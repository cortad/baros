//! Running the baros binary against throwaway repositories. Each test file uses what it needs.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

pub struct Repo {
    pub _dir: TempDir,
    pub root: PathBuf,
}

pub fn baros(dir: &Path, args: &[&str]) -> Output {
    command(dir, args).output().unwrap()
}

pub fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_baros"));
    command
        .args(args)
        .current_dir(dir)
        .env("BAROS_AUTHOR_NAME", "Ana Diaz")
        .env("BAROS_AUTHOR_EMAIL", "ana@example.com")
        .env("NO_COLOR", "1")
        .env(
            "PATH",
            format!(
                "{}:{}",
                Path::new(env!("CARGO_BIN_EXE_baros"))
                    .parent()
                    .unwrap()
                    .display(),
                std::env::var("PATH").unwrap()
            ),
        );
    command
}

pub fn ok(dir: &Path, args: &[&str]) -> String {
    let out = baros(dir, args);
    assert!(
        out.status.success(),
        "baros {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// What a command that succeeds says on stderr, where baros reports what it did.
pub fn said(dir: &Path, args: &[&str]) -> String {
    let out = baros(dir, args);
    assert!(
        out.status.success(),
        "baros {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stderr).unwrap()
}

pub fn fails(dir: &Path, args: &[&str]) -> String {
    let out = baros(dir, args);
    assert!(!out.status.success(), "baros {args:?} should have failed");
    String::from_utf8(out.stderr).unwrap()
}

pub fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

pub fn repo() -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    fs::create_dir(&root).unwrap();
    ok(&root, &["init"]);
    Repo { _dir: dir, root }
}

pub fn objects(root: &Path) -> usize {
    fs::read_dir(root.join(".baros/objects"))
        .unwrap()
        .map(|d| fs::read_dir(d.unwrap().path()).unwrap().count())
        .sum()
}
