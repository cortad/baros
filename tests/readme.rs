//! Every command in README.md, run as written, in the order a reader meets them, in one
//! throwaway project. The commands are read from the README itself, so an edit there that this
//! file does not expect fails here first. Two need the network and are left out: `cargo install`
//! and the `git clone` of the four-agent example, whose script tests/examples.rs runs.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use common::*;

const README: &str = include_str!("../README.md");

/// The lines of each `sh` code block, in order.
fn blocks() -> Vec<Vec<&'static str>> {
    let mut out = Vec::new();
    let mut lines = README.lines();
    while let Some(line) = lines.next() {
        if line == "```sh" {
            out.push(lines.by_ref().take_while(|l| *l != "```").collect());
        }
    }
    out
}

#[test]
fn the_readme_shows_the_commands_this_file_runs() {
    assert_eq!(
        blocks(),
        [
            vec!["cargo install --locked --git https://github.com/cortad/baros --tag v0.3.0"],
            vec![
                "baros init",
                "baros add train.py data",
                "baros commit -m \"First model\"",
                "baros run -o checkpoints -- python train.py",
            ],
            vec!["baros runs"],
            vec![
                "baros worktree add ../wider -b wider",
                "baros runs --sort loss",
                "baros merge <run>",
            ],
            vec![
                "git clone --depth 1 --branch v0.3.0 https://github.com/cortad/baros.git",
                "cd baros",
                "sh examples/agents/run.sh",
            ],
            vec![
                "baros remote add origin s3://bucket/experiments",
                "baros push",
            ],
        ]
    );
    assert!(README.contains("clone once with `baros clone s3://bucket/experiments`"));
    assert!(README.contains("`baros fetch` brings down the history"));
}

/// A training script that writes a checkpoint and reports its loss, as `python train.py` would.
fn train_py(loss: &str) -> String {
    format!(
        "import os, subprocess\n\
         LOSS = {loss}\n\
         os.makedirs(\"checkpoints\", exist_ok=True)\n\
         open(\"checkpoints/model.pt\", \"w\").write(\"loss %s\\n\" % LOSS)\n\
         subprocess.check_call([\"baros\", \"metric\", \"loss\", str(LOSS)])\n"
    )
}

struct Reader {
    _dir: tempfile::TempDir,
    home: PathBuf,
    bin: PathBuf,
}

impl Reader {
    /// Runs one README line in `dir` through sh, with a clean environment: no AWS settings, a
    /// home of its own, and `python` meaning python3.
    fn sh(&self, dir: &Path, line: &str) -> (Output, Duration) {
        let baros = Path::new(env!("CARGO_BIN_EXE_baros")).parent().unwrap();
        let started = Instant::now();
        let out = Command::new("sh")
            .args(["-c", line])
            .current_dir(dir)
            .env_clear()
            .env(
                "PATH",
                format!("{}:{}:/usr/bin:/bin", self.bin.display(), baros.display()),
            )
            .env("HOME", &self.home)
            .env("NO_COLOR", "1")
            .env("BAROS_AUTHOR_NAME", "Ana Diaz")
            .env("BAROS_AUTHOR_EMAIL", "ana@example.com")
            .output()
            .unwrap();
        (out, started.elapsed())
    }

    fn ok(&self, dir: &Path, line: &str) -> String {
        let (out, _) = self.sh(dir, line);
        assert!(
            out.status.success(),
            "{line}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// A line that must fail at once, without waiting on the network, and what it said.
    fn refused(&self, dir: &Path, line: &str) -> String {
        let (out, took) = self.sh(dir, line);
        assert!(
            !out.status.success(),
            "{line} should fail without credentials"
        );
        assert!(took < Duration::from_secs(10), "{line} took {took:?}");
        String::from_utf8(out.stderr).unwrap()
    }
}

fn python3() -> Option<PathBuf> {
    std::env::var("PATH")
        .ok()?
        .split(':')
        .map(|dir| Path::new(dir).join("python3"))
        .find(|p| p.is_file())
}

#[test]
fn the_readme_commands_run_as_written() {
    let Some(python3) = python3() else {
        eprintln!("skipped: the README's training script needs python3");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let reader = Reader {
        home: dir.path().join("home"),
        bin: dir.path().join("bin"),
        _dir: dir,
    };
    fs::create_dir(&reader.home).unwrap();
    fs::create_dir(&reader.bin).unwrap();
    symlink(&python3, reader.bin.join("python")).unwrap();
    let project = reader.home.join("project");
    fs::create_dir_all(project.join("data")).unwrap();
    fs::write(project.join("data/train.csv"), "x,y\n1,2\n").unwrap();
    fs::write(project.join("train.py"), train_py("0.5")).unwrap();

    let blocks = blocks();
    for line in &blocks[1] {
        reader.ok(&project, line);
    }
    fs::write(project.join("train.py"), train_py("0.25")).unwrap();
    reader.ok(&project, blocks[1][3]);
    let runs = reader.ok(&project, blocks[2][0]);
    assert_eq!(runs.lines().count(), 2, "{runs}");

    let [worktree, sorted, merge] = &blocks[3][..] else {
        panic!("{:?}", blocks[3]);
    };
    reader.ok(&project, worktree);
    assert!(reader.home.join("wider/train.py").is_file());
    let ranked = reader.ok(&project, sorted);
    let best = ranked.lines().next().unwrap();
    assert!(best.contains("loss 0.25"), "{ranked}");
    let id = best.split_whitespace().next().unwrap();
    reader.ok(&project, &merge.replace("<run>", id));
    assert_eq!(reader.ok(&project, "baros status -s"), "");
    assert_eq!(
        fs::read_to_string(project.join("checkpoints/model.pt")).unwrap(),
        "loss 0.25\n"
    );
    assert_eq!(
        fs::read_to_string(project.join("train.py")).unwrap(),
        train_py("0.25")
    );

    let [remote, push] = &blocks[5][..] else {
        panic!("{:?}", blocks[5]);
    };
    assert!(
        reader
            .refused(&project, remote)
            .contains("no S3 credentials")
    );
    assert!(reader.refused(&project, push).contains("no remote"));
    let clone = reader.refused(&reader.home, "baros clone s3://bucket/experiments");
    assert!(clone.contains("no S3 credentials"), "{clone}");
    assert!(!reader.home.join("experiments").exists());
    assert!(
        reader
            .refused(&project, "baros fetch")
            .contains("no remote")
    );
}

#[test]
fn merging_a_run_keeps_the_edit_it_ran_on_and_refuses_to_lose_another() {
    let r = repo();
    fs::write(
        r.root.join("train.sh"),
        "lr=1\nmkdir -p ck && echo $lr > ck/w\n",
    )
    .unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Train"]);
    ok(&r.root, &["run", "-o", "ck", "--", "sh", "train.sh"]);
    let committed_run = ok(&r.root, &["runs"])
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    fs::write(
        r.root.join("train.sh"),
        "lr=2\nmkdir -p ck && echo $lr > ck/w\n",
    )
    .unwrap();
    ok(&r.root, &["run", "-o", "ck", "--", "sh", "train.sh"]);
    let edited_run = ok(&r.root, &["runs"])
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();

    let err = fails(&r.root, &["merge", &committed_run]);
    assert!(err.contains("your working tree has changes"), "{err}");
    assert_eq!(
        fs::read_to_string(r.root.join("train.sh")).unwrap(),
        "lr=2\nmkdir -p ck && echo $lr > ck/w\n"
    );

    fs::write(r.root.join("notes.txt"), "mine\n").unwrap();
    ok(&r.root, &["merge", &edited_run]);
    assert_eq!(ok(&r.root, &["status", "-s"]), "?? notes.txt\n");
    assert_eq!(fs::read_to_string(r.root.join("ck/w")).unwrap(), "2\n");
    let log = ok(&r.root, &["log", "--oneline"]);
    assert_eq!(log.lines().count(), 2, "{log}");
}
