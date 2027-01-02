//! Several baros commands at once in one repository: the working-tree lock makes add, checkout
//! and a run's snapshot take turns, the repository lock keeps refs and the index whole, and
//! whoever waits or loses says so.

mod common;

use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::process::{Child, Output, Stdio};
use std::thread;
use std::time::Duration;

use common::*;

const WAITING: &str = "waiting for another baros command to finish with the working tree";

/// Takes the lock a baros command takes on `lock`, as another baros would, until dropped.
fn hold(lock: &Path) -> File {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .unwrap();
    file.lock().unwrap();
    file
}

fn start(dir: &Path, args: &[&str]) -> Child {
    command(dir, args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn all(children: Vec<Child>) -> Vec<Output> {
    children
        .into_iter()
        .map(|c| c.wait_with_output().unwrap())
        .collect()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn committed(files: &[(&str, &str)]) -> Repo {
    let r = repo();
    for (name, body) in files {
        fs::write(r.root.join(name), body).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "First"]);
    r
}

#[test]
fn add_and_checkout_wait_for_the_working_tree_and_say_so() {
    let r = committed(&[("a.txt", "a\n")]);
    ok(&r.root, &["branch", "other"]);
    fs::write(r.root.join("b.txt"), "b\n").unwrap();

    let held = hold(&r.root.join(".baros/worktree.lock"));
    let mut add = start(&r.root, &["add", "b.txt"]);
    thread::sleep(Duration::from_millis(1500));
    assert!(add.try_wait().unwrap().is_none(), "add ran under the lock");
    drop(held);
    let added = add.wait_with_output().unwrap();
    assert!(added.status.success(), "{}", text(&added.stderr));
    assert!(text(&added.stderr).contains(WAITING));

    let held = hold(&r.root.join(".baros/worktree.lock"));
    let mut checkout = start(&r.root, &["checkout", "other"]);
    thread::sleep(Duration::from_millis(1500));
    assert!(checkout.try_wait().unwrap().is_none());
    drop(held);
    let out = checkout.wait_with_output().unwrap();
    let err = text(&out.stderr);
    assert!(err.contains(WAITING), "{err}");
    assert!(!out.status.success() && err.contains("--force"), "{err}");
    assert_eq!(ok(&r.root, &["status", "-s"]), "A  b.txt\n");
}

#[test]
fn a_commit_goes_through_while_an_add_is_under_way() {
    let r = committed(&[("a.txt", "a\n")]);
    fs::write(r.root.join("a.txt"), "a2\n").unwrap();
    ok(&r.root, &["add", "a.txt"]);
    fs::write(r.root.join("big.txt"), "big\n").unwrap();

    let held = hold(&r.root.join(".baros/worktree.lock"));
    let add = start(&r.root, &["add", "big.txt"]);
    thread::sleep(Duration::from_millis(300));
    ok(&r.root, &["commit", "-m", "During the add"]);
    drop(held);
    let added = add.wait_with_output().unwrap();
    assert!(added.status.success(), "{}", text(&added.stderr));

    assert_eq!(ok(&r.root, &["status", "-s"]), "A  big.txt\n");
    ok(&r.root, &["commit", "-m", "After the add"]);
    let log = ok(&r.root, &["log", "--oneline"]);
    assert_eq!(log.lines().count(), 3, "{log}");
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
}

#[test]
fn a_checkout_racing_an_add_ends_one_way_or_the_other_whole() {
    let r = committed(&[("a.txt", "a\n")]);
    ok(&r.root, &["branch", "other"]);
    fs::write(r.root.join("new.txt"), "new\n").unwrap();

    let held = hold(&r.root.join(".baros/worktree.lock"));
    let add = start(&r.root, &["add", "new.txt"]);
    let checkout = start(&r.root, &["checkout", "other"]);
    thread::sleep(Duration::from_millis(1500));
    drop(held);
    let [added, checked] = <[Output; 2]>::try_from(all(vec![add, checkout])).unwrap();
    assert!(added.status.success(), "{}", text(&added.stderr));
    let status = ok(&r.root, &["status"]);
    if checked.status.success() {
        assert!(status.contains("On branch other"), "{status}");
    } else {
        assert!(text(&checked.stderr).contains("--force"));
        assert!(status.contains("On branch main"), "{status}");
    }
    assert!(status.contains("new file: new.txt"), "{status}");
}

#[test]
fn racing_creators_of_one_name_leave_one_winner() {
    let r = committed(&[("a.txt", "a\n")]);
    let parent = r.root.parent().unwrap();
    for (args, refusal) in [
        (
            vec![vec!["branch", "same"]; 8],
            "a branch named same already exists",
        ),
        (vec![vec!["tag", "v1"]; 8], "a tag named v1 already exists"),
        (
            (0..4)
                .map(|i| {
                    vec![
                        "worktree",
                        "add",
                        ["../w0", "../w1", "../w2", "../w3"][i],
                        "-b",
                        "shared",
                    ]
                })
                .collect(),
            "a branch named shared already exists",
        ),
    ] {
        let outs = all(args.iter().map(|a| start(&r.root, a)).collect());
        let won = outs.iter().filter(|o| o.status.success()).count();
        assert_eq!(won, 1, "{args:?}");
        for out in outs.iter().filter(|o| !o.status.success()) {
            assert!(text(&out.stderr).contains(refusal), "{}", text(&out.stderr));
        }
    }
    let trees = ok(&r.root, &["worktree", "list"]);
    assert_eq!(trees.matches("[shared]").count(), 1, "{trees}");
    let made = (0..4)
        .filter(|i| parent.join(format!("w{i}/a.txt")).exists())
        .count();
    assert_eq!(made, 1);
}

#[test]
fn many_adds_at_once_stage_every_file() {
    let r = committed(&[("a.txt", "a\n")]);
    let names: Vec<String> = (0..16).map(|i| format!("n{i:02}.txt")).collect();
    for name in &names {
        fs::write(r.root.join(name), format!("{name}\n")).unwrap();
    }
    let outs = all(names.iter().map(|n| start(&r.root, &["add", n])).collect());
    for out in &outs {
        assert!(out.status.success(), "{}", text(&out.stderr));
    }
    let expected: String = names.iter().map(|n| format!("A  {n}\n")).collect();
    assert_eq!(ok(&r.root, &["status", "-s"]), expected);
}

#[test]
fn runs_started_together_keep_their_own_metrics_and_outputs() {
    let r = committed(&[(
        "train.sh",
        "mkdir -p out/$1 && echo $1 > out/$1/w && baros metric loss $2 && sleep 0.3\n",
    )]);
    let outs = all((0..6)
        .map(|i| {
            let (name, loss) = (format!("r{i}"), i.to_string());
            let param = format!("i={i}");
            let output = format!("out/{name}");
            start(
                &r.root,
                &[
                    "run", "-p", &param, "-o", &output, "--", "sh", "train.sh", &name, &loss,
                ],
            )
        })
        .collect());
    for out in &outs {
        assert!(out.status.success(), "{}", text(&out.stderr));
    }
    let runs = ok(&r.root, &["runs", "--sort", "loss"]);
    let ids: Vec<&str> = runs
        .lines()
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(ids.len(), 6, "{runs}");
    for (i, id) in ids.iter().enumerate() {
        let show = ok(&r.root, &["show", id]);
        assert!(show.contains(&format!("param  i = {i}\n")), "{show}");
        assert!(show.contains(&format!("metric loss {i}\n")), "{show}");
        fs::remove_dir_all(r.root.join("out")).unwrap();
        ok(&r.root, &["checkout", "--force", id]);
        let kept: Vec<String> = fs::read_dir(r.root.join("out"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(kept, [format!("r{i}")], "{id}");
        assert_eq!(
            fs::read_to_string(r.root.join(format!("out/r{i}/w"))).unwrap(),
            format!("r{i}\n")
        );
    }
}

#[test]
fn runs_can_be_listed_and_shown_while_others_are_deleted() {
    let r = committed(&[("a.txt", "a\n")]);
    for _ in 0..60 {
        ok(&r.root, &["run", "--", "true"]);
    }
    let runs = ok(&r.root, &["runs", "-n", "100"]);
    let ids: Vec<&str> = runs
        .lines()
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    let (doomed, kept) = ids.split_at(50);
    for round in doomed.chunks(10) {
        let mut children: Vec<Child> = round
            .iter()
            .map(|id| start(&r.root, &["runs", "--delete", id]))
            .collect();
        for _ in 0..8 {
            children.push(start(&r.root, &["runs", "-n", "100"]));
        }
        children.push(start(&r.root, &["show", kept[0]]));
        children.push(start(&r.root, &["compare", kept[1], kept[2]]));
        for out in all(children) {
            assert!(out.status.success(), "{}", text(&out.stderr));
        }
    }
    assert_eq!(ok(&r.root, &["runs", "-n", "100"]).lines().count(), 10);
}

/// Thirty seconds of waiting. Run it with `cargo test --test concurrent -- --ignored`.
#[test]
#[ignore = "waits out the 30 s a command gives the repository lock"]
fn a_lock_held_too_long_is_named_with_what_to_do() {
    let r = committed(&[("a.txt", "a\n")]);
    fs::write(r.root.join("a.txt"), "a2\n").unwrap();
    ok(&r.root, &["add", "a.txt"]);
    let _held = hold(&r.root.join(".baros/lock"));
    let err = fails(&r.root, &["commit", "-m", "Blocked"]);
    assert!(err.contains("another baros process has held"), "{err}");
    assert!(err.contains(".baros/lock for 30s"), "{err}");
    assert!(err.contains("wait for it to finish, or stop it"), "{err}");
}
