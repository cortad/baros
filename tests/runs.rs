mod common;

use std::fs;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::*;

#[test]
fn runs_record_metrics_outcomes_and_outputs() {
    let r = repo();
    fs::write(
        r.root.join("train.sh"),
        "#!/bin/sh\nbaros metric loss 0.9 --step 1\nbaros metric loss 0.5 --step 2\necho \"acc 0.8\" >> \"$BAROS_METRICS\"\n\
         mkdir -p out && echo weights > out/model.bin\nexit \"${1:-0}\"\n",
    )
    .unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Script"]);
    let first = baros(
        &r.root,
        &[
            "run", "-m", "baseline", "-p", "lr=1e-3", "-o", "out", "--", "sh", "train.sh",
        ],
    );
    assert!(first.status.success());
    let failed = baros(
        &r.root,
        &[
            "run", "-m", "broken", "-p", "lr=1", "--", "sh", "train.sh", "7",
        ],
    );
    assert_eq!(failed.status.code(), Some(7));

    let runs = ok(&r.root, &["runs"]);
    let ids: Vec<&str> = runs
        .lines()
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(runs.lines().next().unwrap().contains("exit 7"));
    let show = ok(&r.root, &["show", ids[1]]);
    assert!(
        show.contains("metric loss 0.5")
            && show.contains("metric acc 0.8")
            && show.contains("lr = 1e-3")
    );

    let usage = fails(&r.root, &["compare", ids[0]]);
    assert!(usage.contains("<run-or-rev> <run-or-rev>..."), "{usage}");
    let compare = ok(&r.root, &["compare", ids[1], ids[0]]);
    assert!(compare.contains("lr") && compare.contains("1e-3") && compare.contains("exit 7"));

    ok(&r.root, &["checkout", ids[1]]);
    assert_eq!(
        fs::read_to_string(r.root.join("out/model.bin")).unwrap(),
        "weights\n"
    );
}

#[test]
fn unreadable_metric_lines_are_counted() {
    let r = repo();
    fs::write(r.root.join("a"), "a").unwrap();
    ok(&r.root, &["add", "a"]);
    ok(&r.root, &["commit", "-m", "A"]);
    let out = baros(
        &r.root,
        &[
            "run",
            "--",
            "sh",
            "-c",
            "echo 'loss=0.5' >> \"$BAROS_METRICS\"; baros metric acc 0.9",
        ],
    );
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("ignored 1 line of $BAROS_METRICS"), "{err}");
    assert!(err.contains("acc 0.9"), "{err}");
}

#[test]
fn metric_outside_a_run_says_how_to_start_one() {
    let r = repo();
    assert!(fails(&r.root, &["metric", "loss", "1"]).contains("baros run"));
}

#[test]
fn a_run_starts_where_dash_c_points() {
    let r = repo();
    let parent = r.root.parent().unwrap();
    let out = ok(parent, &["-C", "project", "run", "--", "pwd"]);
    assert_eq!(
        std::path::Path::new(out.trim()).canonicalize().unwrap(),
        r.root.canonicalize().unwrap()
    );
}

#[test]
fn checking_out_a_run_gives_back_the_files_it_ran_on() {
    let r = repo();
    fs::write(r.root.join("train.py"), "lr = 1\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    fs::write(r.root.join("train.py"), "lr = 2\n").unwrap();
    ok(&r.root, &["run", "--", "true"]);
    let runs = ok(&r.root, &["runs"]);
    let id = runs.split_whitespace().next().unwrap().to_owned();
    ok(&r.root, &["switch", "--force", "main"]);
    assert_eq!(
        fs::read_to_string(r.root.join("train.py")).unwrap(),
        "lr = 1\n"
    );
    let said_back = said(&r.root, &["checkout", &id]);
    assert!(
        said_back.contains(&format!("with the files run {id} ran on")),
        "{said_back}"
    );
    assert_eq!(
        fs::read_to_string(r.root.join("train.py")).unwrap(),
        "lr = 2\n"
    );
    assert!(ok(&r.root, &["status", "-s"]).contains("M  train.py"));

    ok(&r.root, &["switch", "--force", "main"]);
    assert!(fails(&r.root, &["runs", "-d", &id, "0000000000000"]).contains("nothing was deleted"));
    assert!(ok(&r.root, &["runs"]).contains(&id));
    assert!(said(&r.root, &["runs", "-d", &id]).contains(&format!("deleted run {id}")));
    assert!(ok(&r.root, &["runs"]).is_empty());
    assert!(fails(&r.root, &["runs", "-d", &id]).contains("see `baros runs`"));
}

#[test]
fn a_token_in_the_message_is_masked_in_the_run_and_its_outputs() {
    let r = repo();
    let token = format!("hf_{}", "a".repeat(34));
    let message = format!("retry with {token}");
    let err = said(
        &r.root,
        &[
            "run",
            "-m",
            &message,
            "-o",
            "out",
            "--",
            "sh",
            "-c",
            "echo x > out",
        ],
    );
    assert!(
        err.contains("masked in the record: a value shaped like an access token"),
        "{err}"
    );
    let id = ok(&r.root, &["runs"])
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    for kept in [
        ok(&r.root, &["show", &id]),
        ok(&r.root, &["log", "--oneline", &id]),
    ] {
        assert!(
            kept.contains("retry with ***") && !kept.contains(&token),
            "{kept}"
        );
    }
}

#[test]
fn outputs_that_never_appear_are_named_in_the_warning() {
    let r = repo();
    let err = said(&r.root, &["run", "-o", "out", "-o", "logs", "--", "true"]);
    assert!(err.contains("none of the outputs out, logs exist"), "{err}");
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "gave up waiting for {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_run_whose_baros_is_killed_is_recorded_and_its_command_stopped() {
    let r = repo();
    let pid_file = r.root.join("pid");
    let mut baros = command(
        &r.root,
        &[
            "run",
            "-m",
            "long",
            "--",
            "sh",
            "-c",
            "baros metric loss 0.5 && echo $$ > pid.tmp && mv pid.tmp pid && exec sleep 60",
        ],
    )
    .spawn()
    .unwrap();
    wait_for("the command to start", || pid_file.exists());
    assert_eq!(
        ok(&r.root, &["runs"]),
        "",
        "a run still going is not listed"
    );
    baros.kill().unwrap();
    baros.wait().unwrap();
    let pid = fs::read_to_string(&pid_file).unwrap().trim().to_owned();
    wait_for("the command to be stopped", || {
        !Command::new("kill")
            .args(["-0", &pid])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    });

    let runs = ok(&r.root, &["runs"]);
    assert!(
        runs.lines().count() == 1 && runs.contains("unknown") && runs.ends_with("long\n"),
        "{runs}"
    );
    let id = runs.split_whitespace().next().unwrap();
    let show = ok(&r.root, &["show", id]);
    assert!(
        show.contains("Outcome: unknown") && show.contains("metric loss 0.5"),
        "{show}"
    );
    assert_eq!(fs::read_dir(r.root.join(".baros/runs")).unwrap().count(), 0);
}

#[test]
fn a_sigterm_to_baros_reaches_the_command_and_is_recorded() {
    let r = repo();
    let mut baros = command(
        &r.root,
        &[
            "run",
            "--",
            "sh",
            "-c",
            "echo started > started.tmp && mv started.tmp started && exec sleep 60",
        ],
    )
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    wait_for("the command to start", || r.root.join("started").exists());
    let sent = Command::new("kill")
        .args(["-TERM", &baros.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    assert_eq!(baros.wait().unwrap().code(), Some(143));
    assert!(ok(&r.root, &["runs"]).contains("signal 15"));
}

#[test]
fn a_command_that_cannot_start_leaves_nothing_behind() {
    let r = repo();
    assert!(fails(&r.root, &["run", "--", "/no/such/program"]).contains("cannot start"));
    assert_eq!(fs::read_dir(r.root.join(".baros/runs")).unwrap().count(), 0);
}

#[test]
fn a_reader_that_stops_early_does_not_cost_the_record() {
    let r = repo();
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "'{}' run -o out -- sh -c 'echo first; echo x > out; sleep 0.3' 2>&1 | head -1",
            env!("CARGO_BIN_EXE_baros")
        ))
        .current_dir(&r.root)
        .env("BAROS_AUTHOR_NAME", "Ana Diaz")
        .env("BAROS_AUTHOR_EMAIL", "ana@example.com")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "first");
    let runs = ok(&r.root, &["runs"]);
    assert_eq!(runs.lines().count(), 1, "{runs}");
    assert_eq!(fs::read_dir(r.root.join(".baros/runs")).unwrap().count(), 0);
}

#[test]
fn runs_rank_by_a_metric() {
    let r = repo();
    fs::write(
        r.root.join("train.sh"),
        "echo \"acc $2\" >> \"$BAROS_METRICS\"\n[ -z \"$1\" ] || baros metric loss \"$1\"\n",
    )
    .unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Script"]);
    for (message, loss) in [
        ("first", "0.5"),
        ("second", "0.2"),
        ("third", "0.9"),
        ("fourth", ""),
    ] {
        ok(
            &r.root,
            &["run", "-m", message, "--", "sh", "train.sh", loss, "0.7"],
        );
    }
    let order = |args: &[&str]| -> Vec<String> {
        ok(&r.root, args)
            .lines()
            .map(|l| l.split_whitespace().last().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        order(&["runs", "--sort", "loss"]),
        ["second", "first", "third", "fourth"]
    );
    assert_eq!(
        order(&["runs", "--sort=-loss"]),
        ["third", "first", "second", "fourth"]
    );
    assert_eq!(order(&["runs", "--sort", "-loss", "-n", "1"]), ["third"]);
    assert!(ok(&r.root, &["runs", "--sort", "loss", "-n", "1"]).contains("loss 0.2  acc 0.7"));
    let typo = fails(&r.root, &["runs", "--sort", "lost"]);
    assert!(typo.contains("no run here reported lost"), "{typo}");
}
