mod common;

use std::fs::{self, File, Permissions};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::thread;
use std::time::Duration;

use common::*;

/// Longer than the thirty seconds the lock on refs and the index waits before it gives up.
const PAST_THE_INDEX_LOCK_PATIENCE: Duration = Duration::from_secs(31);

#[test]
fn status_across_a_tree_large_enough_to_walk_on_every_core() {
    let r = repo();
    for i in 0..1200 {
        let dir = r.root.join(format!("shards/{:02}", i % 40));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{i}.json")), format!("{{\"i\": {i}}}\n")).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Shards"]);
    assert!(ok(&r.root, &["status"]).contains("working tree clean"));

    fs::write(r.root.join("shards/07/7.json"), "{}\n").unwrap();
    fs::remove_file(r.root.join("shards/08/8.json")).unwrap();
    fs::write(r.root.join("shards/09/new.json"), "{}\n").unwrap();
    assert_eq!(
        ok(&r.root, &["status", "-s"]),
        " M shards/07/7.json\n D shards/08/8.json\n?? shards/09/new.json\n"
    );
    ok(&r.root, &["add", "shards/07/7.json"]);
    assert!(ok(&r.root, &["status", "-s"]).starts_with("M  shards/07/7.json\n"));
}

#[test]
fn commits_and_history() {
    let r = repo();
    fs::write(r.root.join("config.yaml"), "lr: 1e-3\n").unwrap();
    fs::create_dir(r.root.join("data")).unwrap();
    fs::write(r.root.join("data/train.jsonl"), "{}\n").unwrap();
    assert!(ok(&r.root, &["status", "-s"]).contains("?? config.yaml"));
    ok(&r.root, &["add", "."]);
    assert_eq!(
        ok(&r.root, &["status", "-s"]),
        "A  config.yaml\nA  data/train.jsonl\n"
    );
    ok(&r.root, &["commit", "-m", "Baseline"]);
    assert!(ok(&r.root, &["status"]).contains("working tree clean"));
    assert!(fails(&r.root, &["commit", "-m", "Again"]).contains("nothing to commit"));

    fs::write(r.root.join("config.yaml"), "lr: 3e-4\n").unwrap();
    assert_eq!(ok(&r.root, &["status", "-s"]), " M config.yaml\n");
    ok(&r.root, &["add", "config.yaml"]);
    ok(&r.root, &["commit", "-m", "Lower the learning rate"]);
    let log = ok(&r.root, &["log", "--oneline"]);
    assert!(
        log.lines()
            .next()
            .unwrap()
            .ends_with("(HEAD -> main) Lower the learning rate")
    );
    assert_eq!(log.lines().count(), 2);
    assert!(ok(&r.root, &["diff", "HEAD~1", "HEAD"]).starts_with("M config.yaml"));
}

#[test]
fn deletions_and_subdirectories() {
    let r = repo();
    fs::create_dir_all(r.root.join("a/b")).unwrap();
    fs::write(r.root.join("a/b/c.txt"), "c").unwrap();
    fs::write(r.root.join("a/d.txt"), "d").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Files"]);
    fs::remove_file(r.root.join("a/d.txt")).unwrap();
    assert_eq!(ok(&r.root, &["status", "-s"]), " D a/d.txt\n");
    ok(&r.root.join("a"), &["add", "."]);
    assert_eq!(ok(&r.root, &["status", "-s"]), "D  a/d.txt\n");
}

#[test]
fn a_changed_checkpoint_stores_only_what_changed() {
    let r = repo();
    let weights = noise(24 << 20, 1);
    fs::write(r.root.join("model.bin"), &weights).unwrap();
    ok(&r.root, &["add", "model.bin"]);
    ok(&r.root, &["commit", "-m", "First checkpoint"]);
    let before = objects(&r.root);

    let mut tuned = weights.clone();
    tuned[12 << 20..(12 << 20) + 4096].copy_from_slice(&noise(4096, 2));
    fs::write(r.root.join("model.bin"), &tuned).unwrap();
    ok(&r.root, &["add", "model.bin"]);
    ok(&r.root, &["commit", "-m", "Fine-tuned"]);
    let added = objects(&r.root) - before;
    assert!(added <= 5, "{added} objects for a 4 KiB change");

    ok(&r.root, &["checkout", "HEAD~1"]);
    assert_eq!(fs::read(r.root.join("model.bin")).unwrap(), weights);
    ok(&r.root, &["switch", "main"]);
    assert_eq!(fs::read(r.root.join("model.bin")).unwrap(), tuned);
}

#[test]
fn branches_switch_the_working_tree() {
    let r = repo();
    fs::write(r.root.join("train.py"), "print(1)\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    ok(&r.root, &["switch", "-c", "ana/wider"]);
    fs::write(r.root.join("train.py"), "print(2)\n").unwrap();
    fs::write(r.root.join("extra.py"), "x\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Two"]);
    ok(&r.root, &["switch", "main"]);
    assert_eq!(
        fs::read_to_string(r.root.join("train.py")).unwrap(),
        "print(1)\n"
    );
    assert!(!r.root.join("extra.py").exists());

    fs::write(r.root.join("train.py"), "dirty\n").unwrap();
    assert!(fails(&r.root, &["switch", "ana/wider"]).contains("commit them first"));
    fs::write(r.root.join("train.py"), "print(1)\n").unwrap();
    ok(&r.root, &["switch", "ana/wider"]);
    assert!(ok(&r.root, &["branch"]).contains("* ana/wider"));
}

#[test]
fn names_that_cannot_sit_side_by_side_are_refused() {
    let r = repo();
    fs::write(r.root.join("a"), "1").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    assert!(fails(&r.root, &["branch", "Main"]).contains("cannot sit beside the branch main"));
    ok(&r.root, &["branch", "ana/x"]);
    assert!(fails(&r.root, &["branch", "ana"]).contains("cannot sit beside the branch ana/x"));
    assert!(fails(&r.root, &["switch", "ana"]).contains("no branch named ana"));
    assert!(fails(&r.root, &["switch", "Main"]).contains("did you mean main?"));
    assert!(fails(&r.root, &["branch", "-d", "Main"]).contains("no branch named Main"));
    assert!(fails(&r.root, &["branch", "-d", "main"]).contains("switch to another branch first"));
    assert!(ok(&r.root, &["log", "--oneline"]).contains("One"));
    ok(&r.root, &["tag", "v1"]);
    assert!(fails(&r.root, &["tag", "V1"]).contains("cannot sit beside the tag v1"));
    assert!(said(&r.root, &["tag", "-d", "v1"]).contains("deleted tag v1"));
    assert!(ok(&r.root, &["tag"]).is_empty());
}

#[test]
fn a_new_branch_carries_uncommitted_work() {
    let r = repo();
    fs::write(r.root.join("a"), "1").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    fs::write(r.root.join("a"), "2").unwrap();
    ok(&r.root, &["switch", "-c", "feat"]);
    assert_eq!(fs::read_to_string(r.root.join("a")).unwrap(), "2");
    assert!(ok(&r.root, &["status", "-s"]).contains(" M a"));
    assert!(ok(&r.root, &["branch"]).contains("* feat"));
}

#[test]
fn leaving_a_detached_commit_says_how_to_keep_it() {
    let r = repo();
    fs::write(r.root.join("a"), "1").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    ok(&r.root, &["checkout", "HEAD~0"]);
    fs::write(r.root.join("a"), "2").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Two"]);
    let left = said(&r.root, &["switch", "main"]);
    assert!(
        left.contains("left") && left.contains("baros branch <name>"),
        "{left}"
    );
    assert!(!said(&r.root, &["checkout", "HEAD"]).contains("left"));
}

#[test]
fn staging_nothing_and_ignored_files() {
    let r = repo();
    ok(&r.root, &["add", "."]);
    fs::write(r.root.join(".barosignore"), "*.log\n").unwrap();
    fs::write(r.root.join("x.log"), "1").unwrap();
    assert!(fails(&r.root, &["add", "x.log"]).contains("x.log is ignored by .barosignore"));
    assert!(fails(&r.root, &["add", "nope"]).contains("did not match any files"));
    fs::write(r.root.join(".baros-tmp-41-0"), "half written").unwrap();
    assert!(!ok(&r.root, &["status", "-s"]).contains("baros-tmp"));
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Ignore"]);
    assert!(ok(&r.root, &["status"]).contains("working tree clean"));
    let err = fails(&r.root, &["log", "nope"]);
    assert!(err.contains("see `baros branch`"), "{err}");
}

#[test]
fn status_lists_the_rest_when_one_file_cannot_be_read() {
    let r = repo();
    for name in ["a", "b", "c"] {
        fs::write(r.root.join(name), name).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Three files"]);
    ok(&r.root, &["branch", "other"]);
    fs::write(r.root.join("a"), "changed").unwrap();
    let b = r.root.join("b");
    fs::set_permissions(&b, Permissions::from_mode(0o000)).unwrap();
    if fs::read(&b).is_ok() {
        return; // root reads every file
    }

    let long = ok(&r.root, &["status"]);
    assert!(long.contains("modified: a"), "{long}");
    assert!(long.contains("cannot tell what changed:\n\tb\n"), "{long}");
    assert!(!long.contains("working tree clean"), "{long}");
    let short = baros(&r.root, &["status", "-s"]);
    assert!(short.status.success());
    assert_eq!(String::from_utf8_lossy(&short.stdout), " M a\n");
    let warned = String::from_utf8_lossy(&short.stderr);
    assert!(
        warned.contains("cannot read b: permission denied"),
        "{warned}"
    );

    fs::write(r.root.join("a"), "a").unwrap();
    let refused = fails(&r.root, &["switch", "other"]);
    assert!(
        refused.contains("your working tree has changes"),
        "{refused}"
    );
    said(&r.root, &["switch", "--force", "other"]);
    assert_eq!(fs::read_to_string(&b).unwrap(), "b");
    assert!(ok(&r.root, &["status"]).contains("working tree clean"));
}

#[test]
fn a_git_file_is_left_out_like_a_git_directory() {
    let r = repo();
    fs::create_dir_all(r.root.join("vendor/lib")).unwrap();
    fs::write(
        r.root.join(".git"),
        "gitdir: ../main/.git/worktrees/project\n",
    )
    .unwrap();
    fs::write(
        r.root.join("vendor/lib/.git"),
        "gitdir: ../../.git/modules/lib\n",
    )
    .unwrap();
    fs::write(r.root.join("vendor/lib/train.py"), "lr = 1\n").unwrap();
    ok(&r.root, &["add", "."]);
    let status = ok(&r.root, &["status", "-s"]);
    assert!(
        status.contains("vendor/lib/train.py") && !status.contains(".git"),
        "{status}"
    );
}

#[test]
fn diff_stores_nothing() {
    let r = repo();
    let mut weights = noise(6 << 20, 3);
    fs::write(r.root.join("weights.bin"), &weights).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    weights[3 << 20..(3 << 20) + 4096].copy_from_slice(&noise(4096, 4));
    fs::write(r.root.join("weights.bin"), &weights).unwrap();
    let before = objects(&r.root);
    let diff = ok(&r.root, &["diff"]);
    assert!(
        diff.contains("M weights.bin") && diff.contains("new"),
        "{diff}"
    );
    assert_eq!(objects(&r.root), before);
}

#[test]
fn output_piped_to_a_reader_that_stops_early_ends_quietly() {
    let r = repo();
    for i in 0..4000 {
        fs::write(
            r.root.join(format!("untracked-file-with-a-long-name-{i}")),
            "x",
        )
        .unwrap();
    }
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "'{}' status | head -1",
            env!("CARGO_BIN_EXE_baros")
        ))
        .current_dir(&r.root)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("panicked"), "{err}");
}

#[test]
fn an_add_waits_for_as_long_as_another_command_holds_the_working_tree() {
    let r = repo();
    fs::write(r.root.join("model.bin"), noise(1 << 20, 3)).unwrap();
    let held = hold_worktree(&r.root);
    let (mut add, mut stderr) = start_waiting(&r.root, &["add", "model.bin"]);
    thread::sleep(PAST_THE_INDEX_LOCK_PATIENCE);
    assert!(add.try_wait().unwrap().is_none());
    drop(held);
    let mut rest = String::new();
    stderr.read_to_string(&mut rest).unwrap();
    assert!(add.wait().unwrap().success(), "{rest}");
    assert_eq!(ok(&r.root, &["status", "-s"]), "A  model.bin\n");
}

#[test]
fn ctrl_c_stops_a_command_waiting_for_the_working_tree() {
    let r = repo();
    fs::write(r.root.join("a"), "1").unwrap();
    let _held = hold_worktree(&r.root);
    let (mut add, _stderr) = start_waiting(&r.root, &["add", "a"]);
    let sent = Command::new("kill")
        .args(["-INT", &add.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    assert_eq!(add.wait().unwrap().signal(), Some(libc::SIGINT));
}

/// Holds the working-tree lock from this process, as another baros command would.
fn hold_worktree(root: &Path) -> File {
    let file = File::create(root.join(".baros/worktree.lock")).unwrap();
    file.lock().unwrap();
    file
}

/// Starts `baros args` and returns once it says it is waiting for the working tree, with the
/// rest of what it says still to be read.
fn start_waiting(root: &Path, args: &[&str]) -> (Child, BufReader<ChildStderr>) {
    let mut child = command(root, args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    assert_eq!(
        line,
        "waiting for another baros command to finish with the working tree\n"
    );
    (child, stderr)
}

#[test]
fn a_message_with_windows_line_endings_is_kept() {
    let r = repo();
    fs::write(r.root.join("a"), "1").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One\r\n\r\nWhy"]);
    assert!(ok(&r.root, &["log"]).contains("Why"));
}

#[test]
fn an_interrupted_init_can_be_finished() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("p");
    fs::create_dir_all(root.join(".baros/objects")).unwrap();
    ok(&root, &["init"]);
    assert!(ok(&root, &["status"]).contains("On branch main"));
    assert!(fails(&root, &["init"]).contains("already holds"));
    let shipped = dir.path().join("shipped");
    fs::create_dir_all(shipped.join(".baros")).unwrap();
    fs::write(shipped.join(".baros/config"), "[remote \"origin\"]\n").unwrap();
    assert!(fails(&shipped, &["init"]).contains("did not make, with config in it"));
}

#[test]
fn log_follows_one_model_through_the_history() {
    let r = repo();
    let models = r.root.join("models");
    fs::create_dir(&models).unwrap();
    let commit = |message: &str| {
        ok(&r.root, &["add", "."]);
        ok(&r.root, &["commit", "-m", message]);
    };
    fs::write(models.join("extractor.bin"), noise(1 << 20, 10)).unwrap();
    fs::write(models.join("classifier.bin"), noise(1 << 20, 20)).unwrap();
    commit("Both models");
    fs::write(models.join("classifier.bin"), noise(1 << 20, 30)).unwrap();
    commit("Retrain the classifier");
    fs::write(r.root.join("notes.txt"), "lr 3e-4\n").unwrap();
    commit("Notes");
    fs::write(models.join("extractor.bin"), noise(1 << 20, 40)).unwrap();
    commit("Retrain the extractor");
    fs::remove_file(models.join("extractor.bin")).unwrap();
    commit("Retire the extractor");

    let messages = |args: &[&str]| -> Vec<String> {
        ok(&models, args)
            .lines()
            .map(|l| {
                let rest = l.split_once(' ').unwrap().1;
                rest.split_once(") ").map_or(rest, |(_, m)| m).to_owned()
            })
            .collect()
    };
    assert_eq!(
        messages(&["log", "--oneline", "--", "extractor.bin"]),
        [
            "Retire the extractor",
            "Retrain the extractor",
            "Both models"
        ]
    );
    assert_eq!(
        messages(&["log", "--oneline", "-n", "1", "--", "classifier.bin"]),
        ["Retrain the classifier"]
    );
    assert_eq!(
        messages(&["log", "--oneline", "HEAD~2", "--", "."]),
        ["Retrain the classifier", "Both models"]
    );
    assert!(messages(&["log", "--oneline", "--", "missing.bin"]).is_empty());
}

#[test]
fn a_first_commit_needs_no_configured_name() {
    let r = repo();
    let unconfigured = |args: &[&str], user: &str, logname: &str| {
        let mut cmd = command(&r.root, args);
        cmd.env_remove("BAROS_AUTHOR_NAME")
            .env_remove("BAROS_AUTHOR_EMAIL")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("USER", user)
            .env("LOGNAME", logname);
        cmd
    };
    let commit_as = |file: &str, user: &str, logname: &str| {
        fs::write(r.root.join(file), file).unwrap();
        ok(&r.root, &["add", file]);
        let out = unconfigured(&["commit", "-m", file], user, logname)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    let notice = |name: &str| format!("recording the author as {name}, your login name");

    let err = commit_as("a.txt", "ana", "root");
    assert!(ok(&r.root, &["show"]).contains("\nAuthor: ana\n"));
    assert_eq!(err.matches(&notice("ana")).count(), 1, "{err}");
    assert!(err.contains("baros config user.name"), "{err}");
    assert!(err.contains("baros config user.email"), "{err}");

    let err = commit_as("b.txt", " ", "bo");
    assert!(ok(&r.root, &["show"]).contains("\nAuthor: bo\n"));
    assert!(err.contains(&notice("bo")), "{err}");

    fs::write(r.root.join("c.txt"), "c").unwrap();
    ok(&r.root, &["add", "c.txt"]);
    let err = said(&r.root, &["commit", "-m", "c"]);
    assert!(!err.contains("login name"), "{err}");

    let train = ["run", "--", "sh", "-c", "echo training >&2"];
    let out = unconfigured(&train, "ana", "").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    let order = err.find(&notice("ana")).zip(err.find("training"));
    assert!(matches!(order, Some((n, t)) if n < t), "{err}");
}
