//! `baros run --wandb` and `--mlflow` against stand-ins for the wandb and mlflow clients, installed
//! in a virtual environment whose python3 comes first on PATH, as an activated one does.

#[path = "../common/mod.rs"]
mod common;
mod properties;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use serde_json::{Value, json};

use common::*;

const MLFLOW_RUN: &str = "0f3c9a7e5b2d4c1a8e6f0b3d7c9a2e41";

/// The bin directory of a virtual environment, with the stand-in clients or without any.
fn python(with_clients: bool) -> &'static Path {
    static WITH: OnceLock<PathBuf> = OnceLock::new();
    static WITHOUT: OnceLock<PathBuf> = OnceLock::new();
    let (cell, name) = if with_clients {
        (&WITH, "with-clients")
    } else {
        (&WITHOUT, "without-clients")
    };
    cell.get_or_init(|| environment(name, with_clients))
}

fn environment(name: &str, with_clients: bool) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("trackers")
        .join(name);
    let made = Command::new("python3")
        .args(["-m", "venv", "--clear", "--without-pip"])
        .arg(&dir)
        .status()
        .unwrap();
    assert!(made.success(), "python3 -m venv failed");
    let bin = dir.join("bin");
    if with_clients {
        let out = Command::new(bin.join("python3"))
            .args([
                "-I",
                "-c",
                "import sysconfig; print(sysconfig.get_path('purelib'))",
            ])
            .output()
            .unwrap();
        let site = PathBuf::from(String::from_utf8(out.stdout).unwrap().trim());
        let standins = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/trackers/standins");
        for file in [
            "wandb/__init__.py",
            "mlflow/__init__.py",
            "mlflow/entities.py",
        ] {
            fs::create_dir_all(site.join(file).parent().unwrap()).unwrap();
            fs::copy(standins.join(file), site.join(file)).unwrap();
        }
    }
    bin
}

/// Runs baros in `root` with the environment's python3 first on PATH, and the stand-ins writing
/// their calls to the log beside the repository.
fn tracked(root: &Path, args: &[&str], with_clients: bool, env: &[(&str, &str)]) -> Output {
    let baros_dir = Path::new(env!("CARGO_BIN_EXE_baros")).parent().unwrap();
    let path = format!(
        "{}:{}:{}",
        python(with_clients).display(),
        baros_dir.display(),
        std::env::var("PATH").unwrap()
    );
    command(root, args)
        .env("PATH", path)
        .env("TRACKER_LOG", log(root))
        .env_remove("TRACKER_FAIL")
        .env_remove("WANDB_RUN_ID")
        .env_remove("WANDB_BASE_URL")
        .env_remove("MLFLOW_TRACKING_URI")
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

fn log(root: &Path) -> PathBuf {
    root.parent().unwrap().join("tracker.log")
}

/// The calls the stand-ins received, in order.
fn calls(root: &Path) -> Vec<Value> {
    fs::read_to_string(log(root))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn only_run(root: &Path) -> String {
    let runs = ok(root, &["runs"]);
    assert_eq!(runs.lines().count(), 1, "{runs}");
    runs.split_whitespace().next().unwrap().to_owned()
}

fn script(root: &Path, body: &str) {
    fs::write(root.join("train.sh"), body).unwrap();
}

#[test]
fn a_wandb_run_is_linked_and_sent_the_metrics() {
    let r = repo();
    script(
        &r.root,
        "echo \"$WANDB_ENTITY/$WANDB_PROJECT/$WANDB_RUN_ID\" > seen\n\
         baros metric loss 0.9 --step 1\nbaros metric loss 0.5 --step 2\n\
         baros metric acc 0.8 --step 2\nexit 3\n",
    );
    let args = ["run", "--wandb", "team/gpt", "--", "sh", "train.sh"];
    let out = tracked(&r.root, &args, true, &[]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));

    let id = only_run(&r.root);
    let url = format!("https://wandb.ai/team/gpt/runs/{id}");
    let said = stderr(&out);
    assert!(
        said.contains(&format!("sent 3 values to W&B: {url}\n")),
        "{said}"
    );
    let seen = fs::read_to_string(r.root.join("seen")).unwrap();
    assert_eq!(seen, format!("team/gpt/{id}\n"));
    let show = ok(&r.root, &["show", &id]);
    assert!(show.contains(&format!("\nW&B:     {url}\n")), "{show}");
    assert_eq!(
        calls(&r.root),
        [
            json!({"call": "init", "entity": "team", "project": "gpt", "id": id, "resume": "allow"}),
            json!({"call": "config.update", "values": {"baros/run": id}}),
            json!({"call": "define_metric", "name": "baros/step", "step_metric": null}),
            json!({"call": "define_metric", "name": "baros/*", "step_metric": "baros/step"}),
            json!({"call": "log", "data": {"baros/step": 1, "baros/loss": 0.9}}),
            json!({"call": "log", "data": {"baros/step": 2, "baros/loss": 0.5, "baros/acc": 0.8}}),
            json!({"call": "finish", "exit_code": 3}),
        ]
    );
}

#[test]
fn a_sweep_agents_wandb_run_id_is_kept() {
    let r = repo();
    script(&r.root, "echo \"$WANDB_RUN_ID\" > seen\n");
    let args = ["run", "--wandb", "team/gpt", "--", "sh", "train.sh"];
    let out = tracked(&r.root, &args, true, &[("WANDB_RUN_ID", "sweep-7")]);
    assert!(out.status.success(), "{}", stderr(&out));
    let id = only_run(&r.root);
    assert_eq!(
        fs::read_to_string(r.root.join("seen")).unwrap(),
        "sweep-7\n"
    );
    let show = ok(&r.root, &["show", &id]);
    assert!(
        show.contains("W&B:     https://wandb.ai/team/gpt/runs/sweep-7\n"),
        "{show}"
    );
    let calls = calls(&r.root);
    assert_eq!(calls[0]["id"], "sweep-7");
    assert_eq!(calls[1]["values"]["baros/run"], json!(id));

    fs::remove_file(r.root.join("seen")).unwrap();
    let out = tracked(&r.root, &args, true, &[("WANDB_RUN_ID", "a b")]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("WANDB_RUN_ID"), "{}", stderr(&out));
    assert!(!r.root.join("seen").exists());
}

#[test]
fn without_wandb_the_link_is_still_recorded() {
    let r = repo();
    script(&r.root, "baros metric loss 0.5\nexit 4\n");
    let args = ["run", "--wandb", "team/gpt", "--", "sh", "train.sh"];
    let out = tracked(
        &r.root,
        &args,
        false,
        &[("WANDB_BASE_URL", "https://wandb.example.com/")],
    );
    assert_eq!(out.status.code(), Some(4));
    let id = only_run(&r.root);
    let said = stderr(&out);
    assert!(
        said.contains(&format!(
            "warning: the python3 on PATH cannot import wandb, so W&B run team/gpt/{id} did not get the metrics"
        )),
        "{said}"
    );
    let show = ok(&r.root, &["show", &id]);
    assert!(
        show.contains(&format!(
            "W&B:     https://wandb.example.com/team/gpt/runs/{id}\n"
        )),
        "{show}"
    );
}

#[test]
fn an_mlflow_run_is_opened_before_the_command_and_closed_after() {
    let r = repo();
    script(
        &r.root,
        "echo \"$MLFLOW_RUN_ID $MLFLOW_EXPERIMENT_ID\" > seen\n\
         awk 'BEGIN { for (i = 1; i <= 2500; i++) print \"loss\", 1 / i, i }' >> \"$BAROS_METRICS\"\n\
         exit 3\n",
    );
    let tracking = (
        "MLFLOW_TRACKING_URI",
        "https://ana:hunter2@mlflow.example.com/team/",
    );
    let args = ["run", "--mlflow", "gpt small", "--", "sh", "train.sh"];
    let out = tracked(&r.root, &args, true, &[tracking]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));

    let id = only_run(&r.root);
    let url = format!("https://mlflow.example.com/team/#/experiments/7/runs/{MLFLOW_RUN}");
    assert!(stderr(&out).contains(&format!("sent 2500 values to MLflow: {url}\n")));
    let seen = fs::read_to_string(r.root.join("seen")).unwrap();
    assert_eq!(seen, format!("{MLFLOW_RUN} 7\n"));
    let show = ok(&r.root, &["show", &id]);
    assert!(show.contains(&format!("\nMLflow:  {url}\n")), "{show}");
    assert_eq!(objects_holding(&r.root.join(".baros"), b"hunter2"), 0);

    let calls = calls(&r.root);
    assert_eq!(
        calls[0],
        json!({"call": "set_experiment", "name": "gpt small"})
    );
    assert_eq!(
        calls[1],
        json!({"call": "create_run", "experiment_id": "7", "tags": {"baros.run": id}})
    );
    let batches: Vec<&Vec<Value>> = calls[2..5]
        .iter()
        .map(|call| call["metrics"].as_array().unwrap())
        .collect();
    assert_eq!(
        batches.iter().map(|b| b.len()).collect::<Vec<_>>(),
        [1000, 1000, 500]
    );
    let ended = &calls[5]["end_time"];
    assert_eq!(batches[0][0], json!(["baros/loss", 1.0, ended, 1]));
    assert_eq!(batches[2][499], json!(["baros/loss", 0.0004, ended, 2500]));
    assert_eq!(
        calls[5],
        json!({"call": "set_terminated", "run_id": MLFLOW_RUN, "status": "FAILED", "end_time": ended})
    );
    assert_eq!(calls.len(), 6);
}

#[test]
fn without_mlflow_nothing_runs() {
    let r = repo();
    script(&r.root, "touch seen\n");
    let out = tracked(
        &r.root,
        &["run", "--mlflow", "gpt", "--", "sh", "train.sh"],
        false,
        &[],
    );
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("--mlflow needs the mlflow package, and the python3 on PATH cannot import it; nothing ran"),
        "{}",
        stderr(&out)
    );
    assert!(!r.root.join("seen").exists());
    assert_eq!(ok(&r.root, &["runs"]), "");
    assert_eq!(fs::read_dir(r.root.join(".baros/runs")).unwrap().count(), 0);
}

#[test]
fn a_command_that_cannot_start_closes_its_mlflow_run() {
    let r = repo();
    let args = ["run", "--mlflow", "gpt", "--", "./no-such-program"];
    let out = tracked(&r.root, &args, true, &[]);
    assert!(
        stderr(&out).contains("cannot start ./no-such-program"),
        "{}",
        stderr(&out)
    );
    let calls = calls(&r.root);
    assert_eq!(calls.last().unwrap()["call"], "set_terminated");
    assert_eq!(calls.last().unwrap()["status"], "FAILED");
}

#[test]
fn a_tracker_that_fails_costs_only_its_copy() {
    let r = repo();
    script(&r.root, "baros metric loss 0.5\n");
    let failure = (
        "TRACKER_FAIL",
        "cannot reach https://ana:hunter2@wandb.example.com",
    );
    let args = [
        "run", "--wandb", "team/gpt", "--mlflow", "gpt", "--", "sh", "train.sh",
    ];
    let out = tracked(&r.root, &args, true, &[failure]);
    assert!(out.status.success(), "{}", stderr(&out));
    let id = only_run(&r.root);
    let said = stderr(&out);
    for title in [
        format!("W&B run team/gpt/{id}"),
        format!("MLflow run {MLFLOW_RUN}"),
    ] {
        let warning = format!(
            "warning: {title} did not get the metrics: RuntimeError: cannot reach https://***@wandb.example.com\n"
        );
        assert!(said.contains(&warning), "{said}");
    }
    assert!(!said.contains("hunter2"), "{said}");
    let show = ok(&r.root, &["show", &id]);
    assert!(
        show.contains("W&B:") && show.contains("MLflow:  run 0f3c9a7e"),
        "{show}"
    );
}

#[test]
fn a_malformed_wandb_project_is_refused_before_the_command_starts() {
    let r = repo();
    script(&r.root, "touch seen\n");
    for project in ["gpt", "team/gpt/x", "team/..", "team/gpt?x=1"] {
        let said = fails(
            &r.root,
            &["run", "--wandb", project, "--", "sh", "train.sh"],
        );
        assert!(
            said.contains("W&B") || said.contains("entity/project"),
            "{said}"
        );
    }
    assert!(!r.root.join("seen").exists());
    assert_eq!(ok(&r.root, &["runs"]), "");
}
