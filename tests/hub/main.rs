//! `baros export` against a stand-in Hub on this machine. No test reaches huggingface.co.

#[path = "../common/mod.rs"]
mod common;
mod measure;
mod properties;
mod server;

use std::fs;
use std::path::Path;
use std::process::Output;

use common::*;
use server::{LFS_FROM, REPO, StandIn, TOKEN};

fn export(dir: &Path, hub: &StandIn, args: &[&str]) -> Output {
    command(dir, &[&["export"], args].concat())
        .env("HF_ENDPOINT", &hub.endpoint)
        .env("HF_TOKEN", TOKEN)
        .output()
        .unwrap()
}

fn exported(dir: &Path, hub: &StandIn, args: &[&str]) -> String {
    let out = export(dir, hub, args);
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "export {args:?} failed: {said}");
    said
}

fn refused(dir: &Path, hub: &StandIn, args: &[&str]) -> String {
    let out = export(dir, hub, args);
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success(), "export {args:?} should have failed");
    assert!(!err.contains(TOKEN), "{err}");
    err
}

fn to() -> String {
    format!("hf://{REPO}")
}

fn newest_run(dir: &Path) -> String {
    ok(dir, &["runs"])
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

/// A config, a model card, a file the Hub takes whole as an LFS object, and a checkpoint of
/// several chunks that it takes in parts.
fn model() -> Repo {
    let r = repo();
    fs::write(r.root.join("config.json"), r#"{"n_layer": 4}"#).unwrap();
    fs::write(r.root.join("README.md"), "# gpt-small\n").unwrap();
    fs::write(r.root.join("head.bin"), noise(LFS_FROM + 4096, 3)).unwrap();
    fs::write(r.root.join("model.safetensors"), noise(6 * LFS_FROM, 7)).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "First small model"]);
    r
}

#[test]
fn exports_a_branch_and_sends_the_token_only_to_the_hub() {
    let r = model();
    let hub = StandIn::start();
    let said = exported(&r.root, &hub, &["main", &to()]);
    assert!(said.contains("exported 4 files"), "{said}");
    assert!(
        said.contains(&format!("to {} on main as commit", to())),
        "{said}"
    );
    assert!(said.contains("sent 2 LFS objects"), "{said}");

    let state = hub.state();
    let names: Vec<&str> = state.files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        ["README.md", "config.json", "head.bin", "model.safetensors"]
    );
    for name in names {
        assert!(
            state.files[name] == fs::read(r.root.join(name)).unwrap(),
            "{name}"
        );
    }
    let (summary, description) = &state.commits[0];
    assert_eq!(summary, "First small model");
    assert!(
        description.starts_with("Exported with baros from commit "),
        "{description}"
    );

    let parts: Vec<_> = state
        .requests
        .iter()
        .filter(|r| r.path.starts_with("/part/"))
        .collect();
    assert!(
        parts.len() == 6 && parts.iter().all(|p| p.length == LFS_FROM),
        "{parts:?}"
    );
    let whole = state
        .requests
        .iter()
        .filter(|r| r.path.starts_with("/upload/"));
    assert!(whole.clone().count() == 1 && whole.clone().all(|r| r.marked));
    for request in &state.requests {
        assert_eq!(
            request.authorization.is_some(),
            !request.storage,
            "{request:?}"
        );
        assert!(!request.chunked, "{request:?}");
    }
}

#[test]
fn a_second_export_sends_only_what_the_hub_lacks() {
    let r = model();
    let hub = StandIn::start();
    exported(&r.root, &hub, &["main", &to()]);
    let before = hub.state().requests.len();
    fs::write(
        r.root.join("config.json"),
        r#"{"n_layer": 4, "n_ctx": 2048}"#,
    )
    .unwrap();
    ok(&r.root, &["add", "config.json"]);
    ok(&r.root, &["commit", "-m", "Longer context"]);

    let said = exported(&r.root, &hub, &["main", &to()]);
    assert!(said.contains("sent 0 LFS objects"), "{said}");
    assert!(said.contains("skipped 2 the Hub had already"), "{said}");
    let state = hub.state();
    assert!(!state.requests[before..].iter().any(|r| r.storage));
    assert_eq!(
        state.files["config.json"],
        br#"{"n_layer": 4, "n_ctx": 2048}"#
    );
    assert_eq!(state.commits[1].0, "Longer context");
}

#[test]
fn a_run_sends_only_the_outputs_it_kept() {
    let r = repo();
    fs::write(r.root.join("train.py"), "print('training')\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Trainer"]);
    let train = "mkdir -p out/final && printf '{}' > out/final/config.json \
                 && head -c 1500000 /dev/urandom > out/final/model.bin";
    ok(&r.root, &["run", "-o", "out", "--", "sh", "-c", train]);
    let run = newest_run(&r.root);

    let hub = StandIn::start();
    exported(&r.root, &hub, &[&run, &to()]);
    let state = hub.state();
    let names: Vec<&str> = state.files.keys().map(String::as_str).collect();
    assert_eq!(names, ["out/final/config.json", "out/final/model.bin"]);
    assert!(
        state.commits[0]
            .1
            .contains(&format!("the outputs of run {run}"))
    );
    drop(state);

    let hub = StandIn::start();
    exported(&r.root, &hub, &[&run, &to(), "--path", "out/final/"]);
    let state = hub.state();
    let names: Vec<&str> = state.files.keys().map(String::as_str).collect();
    assert_eq!(names, ["config.json", "model.bin"]);
    let model = fs::read(r.root.join("out/final/model.bin")).unwrap();
    assert!(state.files["model.bin"] == model);
    drop(state);

    let err = refused(&r.root, &hub, &[&run, &to(), "--path", "out/missing"]);
    assert!(
        err.contains(&format!("{run} holds no files under out/missing")),
        "{err}"
    );
    let err = refused(&r.root, &hub, &[&run, &to(), "--path", "../out"]);
    assert!(err.contains("unsafe path component"), "{err}");
}

#[test]
fn a_runs_uncommitted_edits_stay_until_the_run_is_named() {
    let r = repo();
    fs::write(r.root.join("config.yaml"), "lr: 1e-3\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Baseline"]);
    let secret = format!("hub_token: hf_{}\n", "a".repeat(34));
    fs::write(r.root.join("config.yaml"), &secret).unwrap();
    let score = "printf 'acc=0.91\\n' > scores.txt";
    ok(
        &r.root,
        &["run", "-o", "scores.txt", "--", "sh", "-c", score],
    );
    let run = newest_run(&r.root);
    ok(&r.root, &["tag", "best", &run]);

    let hub = StandIn::start();
    let err = refused(&r.root, &hub, &["best", &to()]);
    let refusal = format!(
        "run {run} ran on uncommitted edits to config.yaml; `--with-edits {run}` sends them"
    );
    assert!(err.contains(&refusal), "{err}");
    assert!(hub.state().requests.is_empty());

    exported(&r.root, &hub, &[&run, &to()]);
    assert_eq!(hub.state().files.keys().collect::<Vec<_>>(), ["scores.txt"]);
    let err = refused(&r.root, &hub, &["best", &to(), "--with-edits", "nosuchrun"]);
    assert!(err.contains("no run named nosuchrun"), "{err}");
    exported(&r.root, &hub, &["best", &to(), "--with-edits", &run]);
    assert_eq!(hub.state().files["config.yaml"], secret.as_bytes());
}

#[test]
fn the_token_stays_out_of_errors() {
    let r = model();
    let hub = StandIn::start();
    hub.state().refuse = Some((403, format!("token {TOKEN} may not write here")));
    let err = refused(&r.root, &hub, &["main", &to()]);
    let expected = format!("HF_TOKEN may not write to {REPO}: token [HF_TOKEN] may not write here");
    assert!(err.contains(&expected), "{err}");

    hub.state().refuse = Some((401, format!("bad token {TOKEN}")));
    let err = refused(&r.root, &hub, &["main", &to()]);
    assert!(err.contains("the Hub did not accept HF_TOKEN"), "{err}");

    hub.state().refuse = None;
    let err = refused(&r.root, &hub, &["main", "hf://ana/other"]);
    let missing =
        "the Hub has no model repository ana/other with a branch main that HF_TOKEN can see";
    assert!(err.contains(missing), "{err}");
    assert!(hub.state().files.is_empty());
}

#[test]
fn an_export_needs_a_token_a_checked_name_and_encryption() {
    let r = model();
    let hub = StandIn::start();
    let out = command(&r.root, &["export", "main", &to()])
        .env("HF_ENDPOINT", &hub.endpoint)
        .env_remove("HF_TOKEN")
        .output()
        .unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.contains("set HF_TOKEN to a Hub access token that can write to ana/gpt-small"),
        "{err}"
    );

    for endpoint in [
        "http://example.com",
        "https://huggingface.co/api",
        "ftp://127.0.0.1",
    ] {
        let out = command(&r.root, &["export", "main", &to()])
            .env("HF_ENDPOINT", endpoint)
            .env("HF_TOKEN", TOKEN)
            .output()
            .unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(
            !out.status.success() && err.contains("HF_ENDPOINT must be"),
            "{endpoint}: {err}"
        );
    }
    for (args, why) in [
        (["main", "hf://gpt-small"], "is not a Hub repository id"),
        (
            ["main", "ana/gpt-small"],
            "name the model repository as hf://namespace/name",
        ),
        (["nosuchbranch", "hf://ana/gpt-small"], "unknown revision"),
    ] {
        let err = refused(&r.root, &hub, &args);
        assert!(err.contains(why), "{err}");
    }
    let err = refused(&r.root, &hub, &["main", &to(), "--revision", "a..b"]);
    assert!(
        err.contains("is not a branch name the Hub accepts"),
        "{err}"
    );
    assert!(hub.state().requests.is_empty());
}

#[test]
fn files_the_hub_ignores_are_named() {
    let r = model();
    let hub = StandIn::start();
    hub.state().ignored = vec!["README.md".to_owned()];
    let said = exported(&r.root, &hub, &["main", &to()]);
    assert!(said.contains("exported 3 files"), "{said}");
    assert!(
        said.contains("warning: the Hub repository's .gitignore left out README.md"),
        "{said}"
    );
    assert!(!hub.state().files.contains_key("README.md"));
}
