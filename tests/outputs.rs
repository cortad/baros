//! What `baros run -o` keeps: ignored checkpoints yes, credentials no.

mod common;

use std::fs;
use std::path::Path;

use common::*;

fn committed_with_ignores(root: &Path, rules: &str) {
    fs::write(root.join(".barosignore"), rules).unwrap();
    ok(root, &["add", "."]);
    ok(root, &["commit", "-m", "Ignores"]);
}

fn latest_run(root: &Path) -> String {
    let runs = ok(root, &["runs"]);
    runs.split_whitespace().next().unwrap().to_owned()
}

#[test]
fn a_path_named_with_o_is_kept_when_ignored() {
    for rules in ["*.pt\n", "ck/\n"] {
        let r = repo();
        committed_with_ignores(&r.root, rules);
        said(
            &r.root,
            &[
                "run",
                "-o",
                "ck",
                "--",
                "sh",
                "-c",
                "mkdir -p ck && echo w > ck/model.pt && echo m > ck/metrics.json",
            ],
        );
        let run = latest_run(&r.root);
        fs::remove_dir_all(r.root.join("ck")).unwrap();
        ok(&r.root, &["checkout", &run]);
        assert_eq!(
            fs::read_to_string(r.root.join("ck/model.pt")).unwrap(),
            "w\n",
            "{rules:?}"
        );
    }
}

#[test]
fn outputs_of_the_whole_tree_follow_the_ignore_rules_and_say_so() {
    let r = repo();
    committed_with_ignores(&r.root, "*.pt\n");
    let err = said(
        &r.root,
        &[
            "run",
            "-o",
            ".",
            "--",
            "sh",
            "-c",
            "echo w > model.pt && echo r > results.txt",
        ],
    );
    assert!(
        err.contains("-o . leaves out what .barosignore ignores"),
        "{err}"
    );
    let run = latest_run(&r.root);
    fs::remove_file(r.root.join("model.pt")).unwrap();
    fs::remove_file(r.root.join("results.txt")).unwrap();
    ok(&r.root, &["checkout", &run]);
    assert!(r.root.join("results.txt").is_file() && !r.root.join("model.pt").exists());
}

#[test]
fn credentials_stay_out_of_outputs_and_off_the_remote() {
    let r = repo();
    let shared = r.root.parent().unwrap().join("shared");
    fs::write(r.root.join("config.yaml"), "api_key: PLACEHOLDER\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Init"]);
    ok(&r.root, &["remote", "add", "origin", "../shared"]);
    ok(&r.root, &["push"]);

    fs::write(r.root.join("config.yaml"), "api_key: s3cr3t-live-value\n").unwrap();
    fs::write(r.root.join(".env"), "WANDB_API_KEY=wandb-very-secret\n").unwrap();
    fs::create_dir(r.root.join(".ssh")).unwrap();
    fs::write(r.root.join(".ssh/id_ed25519"), "ssh-private-key-body\n").unwrap();
    ok(&r.root, &["run", "-m", "quick test", "--", "true"]);
    let err = said(
        &r.root,
        &["run", "-m", "keep outputs", "-o", ".", "--", "true"],
    );
    assert!(
        err.contains("left .env, .ssh/id_ed25519 out of the outputs"),
        "{err}"
    );
    fs::write(r.root.join("config.yaml"), "api_key: PLACEHOLDER\n").unwrap();
    said(&r.root, &["push"]);
    for secret in [
        &b"s3cr3t-live-value"[..],
        b"wandb-very-secret",
        b"ssh-private-key-body",
    ] {
        assert_eq!(objects_holding(&shared, secret), 0);
    }

    said(&r.root, &["run", "-o", ".env", "--", "true"]);
    said(&r.root, &["push"]);
    assert_eq!(objects_holding(&shared, b"wandb-very-secret"), 1);
}
