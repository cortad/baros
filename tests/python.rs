//! The Python package in python/, with the python3 on the PATH: its own tests, and scripts
//! that log into real runs so that baros's reader checks what the package writes.
mod common;

use std::fs;
use std::process::{Command, Output};

use common::{command, ok, repo};

const PACKAGE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/python");

fn has_python() -> bool {
    let found = Command::new("python3").arg("--version").output().is_ok();
    if !found {
        eprintln!("skipped: the Python package needs python3");
    }
    found
}

fn run_python(root: &std::path::Path, args: &[&str]) -> Output {
    let mut run = vec!["run", "--", "python3"];
    run.extend(args);
    command(root, &run)
        .env("PYTHONPATH", format!("{PACKAGE}/src"))
        .output()
        .unwrap()
}

fn recorded_cleanly(out: &Output) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        !stderr.contains("ignored")
            && !stderr.contains("not recorded")
            && !stderr.contains("cannot record"),
        "{stderr}"
    );
}

#[test]
fn the_python_tests_pass() {
    if !has_python() {
        return;
    }
    let out = Command::new("python3")
        .args(["-I", "-B", &format!("{PACKAGE}/tests/test_log.py")])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_training_script_logs_into_its_run() {
    if !has_python() {
        return;
    }
    let r = repo();
    fs::write(
        r.root.join("train.py"),
        "import baros\n\n\
         for step, loss in enumerate([0.9, 0.5, 0.31], 1):\n    baros.log(loss=loss, step=step)\n\
         baros.log({\"eval/loss\": 0.25}, lr=3e-4)\n",
    )
    .unwrap();
    ok(&r.root, &["add", "train.py"]);
    ok(&r.root, &["commit", "-m", "Script"]);
    recorded_cleanly(&run_python(&r.root, &["train.py"]));
    let runs = ok(&r.root, &["runs"]);
    let id = runs.split_whitespace().next().unwrap();
    let show = ok(&r.root, &["show", id]);
    for metric in [
        "metric loss 0.31",
        "metric eval/loss 0.25",
        "metric lr 0.0003",
    ] {
        assert!(show.contains(metric), "{show}");
    }
}

#[test]
fn baros_reads_every_line_the_package_writes() {
    if !has_python() {
        return;
    }
    let r = repo();
    fs::write(r.root.join("a"), "a").unwrap();
    ok(&r.root, &["add", "a"]);
    ok(&r.root, &["commit", "-m", "First"]);
    let script = format!("{PACKAGE}/tests/log_random.py");
    for seed in ["1", "2", "3"] {
        recorded_cleanly(&run_python(&r.root, &["-I", &script, seed, "1000"]));
    }
}

#[test]
fn the_python_package_has_the_crate_version_and_licenses() {
    let init = fs::read_to_string(format!("{PACKAGE}/src/baros/__init__.py")).unwrap();
    let version = env!("CARGO_PKG_VERSION");
    assert!(
        init.contains(&format!("__version__ = \"{version}\"")),
        "set __version__ in python/src/baros/__init__.py to {version}"
    );
    for license in ["LICENSE-APACHE", "LICENSE-MIT"] {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/");
        assert_eq!(
            fs::read(format!("{PACKAGE}/{license}")).unwrap(),
            fs::read(format!("{root}{license}")).unwrap(),
            "copy {license} into python/"
        );
    }
}
