mod common;

use std::fs;

use common::*;

fn committed() -> Repo {
    let r = repo();
    fs::write(r.root.join("train.py"), "lr = 3e-4\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Baseline"]);
    r
}

#[test]
fn each_working_tree_commits_to_its_own_branch() {
    let r = committed();
    let agent = r.root.with_file_name("agent-1");
    let made = said(&r.root, &["worktree", "add", "../agent-1", "-b", "wider"]);
    assert!(made.contains("on branch wider"), "{made}");
    assert_eq!(
        fs::read_to_string(agent.join("train.py")).unwrap(),
        "lr = 3e-4\n"
    );

    fs::write(agent.join("train.py"), "lr = 1e-4\n").unwrap();
    ok(&agent, &["add", "train.py"]);
    ok(&agent, &["commit", "-m", "Lower the learning rate"]);
    assert!(ok(&agent, &["status", "-s"]).is_empty());
    assert!(ok(&r.root, &["status", "-s"]).is_empty());
    assert_eq!(
        fs::read_to_string(r.root.join("train.py")).unwrap(),
        "lr = 3e-4\n"
    );
    assert!(ok(&r.root, &["log", "--oneline", "wider"]).contains("Lower the learning rate"));
    assert!(!ok(&r.root, &["log", "--oneline"]).contains("Lower the learning rate"));

    ok(
        &agent,
        &[
            "run",
            "-m",
            "lower lr",
            "--",
            "sh",
            "-c",
            "baros metric loss 0.2",
        ],
    );
    assert!(ok(&r.root, &["runs"]).contains("lower lr"));

    let list = ok(&r.root, &["worktree", "list"]);
    let lines: Vec<&str> = list.lines().collect();
    assert_eq!(lines.len(), 2, "{list}");
    assert!(
        lines[0].contains("[main]") && lines[1].contains("[wider]"),
        "{list}"
    );

    said(&r.root, &["merge", "wider"]);
    assert_eq!(
        fs::read_to_string(r.root.join("train.py")).unwrap(),
        "lr = 1e-4\n"
    );
}

#[test]
fn a_branch_is_checked_out_in_one_working_tree_at_a_time() {
    let r = committed();
    let agent = r.root.with_file_name("agent-1");
    ok(&r.root, &["worktree", "add", "../agent-1", "-b", "trial"]);

    let taken = fails(&r.root, &["switch", "trial"]);
    assert!(taken.contains("trial is checked out in"), "{taken}");
    let taken = fails(&agent, &["checkout", "main"]);
    assert!(taken.contains("main is checked out in"), "{taken}");
    let taken = fails(&r.root, &["worktree", "add", "../agent-2", "trial"]);
    assert!(taken.contains("trial is checked out in"), "{taken}");
    assert!(!r.root.with_file_name("agent-2").exists());
    let taken = fails(&r.root, &["branch", "-d", "trial"]);
    assert!(taken.contains("trial is checked out in"), "{taken}");

    ok(&agent, &["switch", "-c", "other"]);
    ok(&r.root, &["switch", "trial"]);
}

#[test]
fn removing_a_working_tree_keeps_its_branch_and_refuses_to_lose_files() {
    let r = committed();
    let agent = r.root.with_file_name("agent-1");
    ok(&r.root, &["worktree", "add", "../agent-1"]);
    assert!(ok(&r.root, &["branch"]).contains("agent-1"));

    fs::create_dir(agent.join("checkpoints")).unwrap();
    fs::write(agent.join("checkpoints/model.bin"), "weights").unwrap();
    let unsaved = fails(&r.root, &["worktree", "remove", "../agent-1"]);
    assert!(
        unsaved.contains("1 file that baros does not track"),
        "{unsaved}"
    );
    fs::write(agent.join(".barosignore"), "checkpoints/\n").unwrap();
    let unsaved = fails(&r.root, &["worktree", "remove", "../agent-1"]);
    assert!(
        unsaved.contains("2 files that baros does not track"),
        "{unsaved}"
    );
    assert!(agent.join("checkpoints/model.bin").exists());

    let here = fails(&agent, &["worktree", "remove", "."]);
    assert!(here.contains("runs in"), "{here}");
    let main = fails(&agent, &["worktree", "remove", "../project"]);
    assert!(main.contains("main working tree"), "{main}");

    let said = said(&r.root, &["worktree", "remove", "--force", "../agent-1"]);
    assert!(said.contains("branch agent-1 stays"), "{said}");
    assert!(!agent.exists());
    assert_eq!(ok(&r.root, &["worktree", "list"]).lines().count(), 1);
    ok(&r.root, &["switch", "agent-1"]);
}

#[test]
fn a_deleted_working_tree_is_forgotten_and_releases_its_branch() {
    let r = committed();
    let agent = r.root.with_file_name("agent-1");
    ok(&r.root, &["worktree", "add", "../agent-1", "-b", "trial"]);
    fs::remove_dir_all(&agent).unwrap();

    assert!(ok(&r.root, &["worktree", "list"]).contains("not found"));
    let gone = fails(&r.root, &["switch", "trial"]);
    assert!(gone.contains("if it was deleted"), "{gone}");
    let said = said(&r.root, &["worktree", "remove", "../agent-1"]);
    assert!(said.contains("which was gone"), "{said}");
    ok(&r.root, &["switch", "trial"]);
}

#[test]
fn a_working_tree_inside_another_is_left_out_of_its_status() {
    let r = committed();
    ok(&r.root, &["worktree", "add", "agents/one", "-b", "one"]);
    assert!(r.root.join("agents/one/train.py").exists());
    assert!(ok(&r.root, &["status", "-s"]).is_empty());
    let one = r.root.join("agents/one");
    fs::write(one.join("notes.txt"), "try a wider layer\n").unwrap();
    assert_eq!(ok(&one, &["status", "-s"]).trim(), "?? notes.txt");
    assert!(ok(&r.root, &["status", "-s"]).is_empty());
}

#[test]
fn a_working_tree_can_start_detached_at_a_run() {
    let r = committed();
    ok(
        &r.root,
        &[
            "run",
            "-m",
            "baseline",
            "-o",
            "out",
            "--",
            "sh",
            "-c",
            "mkdir -p out && echo w > out/model.bin",
        ],
    );
    let id = ok(&r.root, &["runs"])
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    let said = said(&r.root, &["worktree", "add", "../replay", &id]);
    assert!(said.contains("HEAD detached"), "{said}");
    let replay = r.root.with_file_name("replay");
    assert_eq!(
        fs::read_to_string(replay.join("out/model.bin")).unwrap(),
        "w\n"
    );
}

#[test]
fn agents_work_in_parallel_working_trees() {
    let r = committed();
    let agents: Vec<_> = (0..8)
        .map(|i| {
            let main = r.root.clone();
            std::thread::spawn(move || {
                let name = format!("agent-{i}");
                ok(
                    &main,
                    &["worktree", "add", &format!("../{name}"), "-b", &name],
                );
                let tree = main.with_file_name(&name);
                fs::write(tree.join("train.py"), format!("lr = {i}e-5\n")).unwrap();
                ok(&tree, &["add", "train.py"]);
                ok(&tree, &["commit", "-m", &format!("Try lr {i}e-5")]);
                let loss = format!("baros metric loss 0.{i}");
                ok(&tree, &["run", "-m", &name, "--", "sh", "-c", &loss]);
            })
        })
        .collect();
    for agent in agents {
        agent.join().unwrap();
    }
    assert_eq!(ok(&r.root, &["worktree", "list"]).lines().count(), 9);
    assert_eq!(ok(&r.root, &["runs"]).lines().count(), 8);
    for i in 0..8 {
        let log = ok(&r.root, &["log", "--oneline", &format!("agent-{i}")]);
        assert!(log.contains(&format!("Try lr {i}e-5")), "{log}");
    }
    let best = ok(&r.root, &["runs", "--sort", "loss", "-n", "1"]);
    assert!(best.trim_end().ends_with("agent-0"), "{best}");
    said(&r.root, &["merge", "agent-0"]);
    assert_eq!(
        fs::read_to_string(r.root.join("train.py")).unwrap(),
        "lr = 0e-5\n"
    );
}

#[test]
fn agents_adding_the_same_directory_at_once_get_it_once() {
    let r = committed();
    let adds: Vec<_> = (0..6)
        .map(|i| {
            let main = r.root.clone();
            std::thread::spawn(move || {
                baros(
                    &main,
                    &["worktree", "add", "../shared", "-b", &format!("agent-{i}")],
                )
            })
        })
        .collect();
    let outcomes: Vec<_> = adds.into_iter().map(|a| a.join().unwrap()).collect();
    assert_eq!(outcomes.iter().filter(|o| o.status.success()).count(), 1);
    for failed in outcomes.iter().filter(|o| !o.status.success()) {
        let said = String::from_utf8_lossy(&failed.stderr);
        assert!(said.contains("already exists and is not empty"), "{said}");
    }
    assert_eq!(ok(&r.root, &["worktree", "list"]).lines().count(), 2);
    assert!(ok(&r.root.with_file_name("shared"), &["status", "-s"]).is_empty());
}

#[test]
fn a_moved_working_tree_records_where_it_is_now() {
    let r = committed();
    ok(&r.root, &["worktree", "add", "../agent-1", "-b", "trial"]);
    let moved = r.root.with_file_name("agent-x");
    fs::rename(r.root.with_file_name("agent-1"), &moved).unwrap();
    assert!(ok(&r.root, &["worktree", "list"]).contains("not found; if it was moved"));
    let taken = fails(&r.root, &["switch", "trial"]);
    assert!(taken.contains("If that working tree was moved"), "{taken}");

    assert!(ok(&moved, &["status", "-s"]).is_empty());
    let list = ok(&r.root, &["worktree", "list"]);
    assert!(
        list.contains("agent-x") && !list.contains("not found"),
        "{list}"
    );
    assert!(fails(&r.root, &["switch", "trial"]).contains("trial is checked out in"));
}

/// Bug hunt #5: `cp -R ../wider ../copy` made a second directory that drove the same HEAD and
/// index, and each one's commits deleted the other's files.
#[test]
fn a_copied_working_tree_is_refused_while_the_original_is_there() {
    let r = committed();
    ok(&r.root, &["worktree", "add", "../wider", "-b", "wider"]);
    let (wider, copy) = (
        r.root.with_file_name("wider"),
        r.root.with_file_name("copy"),
    );
    let copied = std::process::Command::new("cp")
        .arg("-R")
        .arg(&wider)
        .arg(&copy)
        .status()
        .unwrap();
    assert!(copied.success());
    let refused = fails(&copy, &["status"]);
    assert!(
        refused.contains("is a copy of the working tree at"),
        "{refused}"
    );

    fs::write(wider.join("m"), "m\n").unwrap();
    ok(&wider, &["add", "."]);
    ok(&wider, &["commit", "-m", "frommoved"]);
    fs::write(copy.join("c"), "c\n").unwrap();
    assert!(fails(&copy, &["add", "."]).contains("is a copy"));
    assert!(fails(&copy, &["commit", "-m", "fromcopy"]).contains("is a copy"));
    assert!(ok(&wider, &["log", "--oneline"]).contains("frommoved"));
    assert!(ok(&wider, &["status", "-s"]).is_empty());

    fs::remove_dir_all(&wider).unwrap();
    assert!(ok(&copy, &["status", "-s"]).contains("?? c"));
    assert!(ok(&r.root, &["worktree", "list"]).contains("copy"));
}

#[test]
fn a_working_tree_cannot_go_inside_the_repository() {
    let r = committed();
    let inside = fails(
        &r.root,
        &["worktree", "add", ".baros/refs/heads/x", "-b", "y"],
    );
    assert!(
        inside.contains("inside the repository's own directory"),
        "{inside}"
    );
    assert!(!r.root.join(".baros/refs/heads/x").exists());
    assert!(ok(&r.root, &["branch"]).contains("main"));
}

#[test]
fn a_path_that_reaches_the_repository_through_dot_dot_changes_nothing() {
    let r = committed();
    for sneaky in [
        "nothing/../.baros/b/c",
        "nothing/../.baros/config/x",
        "nothing/../.baros/refs/heads/topic/x",
        "nothing/../.baros/refs/tags",
    ] {
        let refused = fails(&r.root, &["worktree", "add", sneaky, "-b", "y"]);
        assert!(
            refused.contains("inside the repository's own directory"),
            "{refused}"
        );
    }
    for gone in [
        "nothing",
        ".baros/b",
        ".baros/config",
        ".baros/refs/heads/topic",
    ] {
        assert!(!r.root.join(gone).exists(), "{gone}");
    }
    assert!(r.root.join(".baros/refs/tags").is_dir());
    ok(&r.root, &["config", "user.name", "Ana"]);
    ok(&r.root, &["branch", "topic"]);
    assert_eq!(ok(&r.root, &["worktree", "list"]).lines().count(), 1);
}

#[cfg(unix)]
#[test]
fn a_dangling_link_that_making_the_path_would_bring_to_life_is_refused() {
    let r = committed();
    std::os::unix::fs::symlink("made/../.baros/refs", r.root.join("dl")).unwrap();
    let refused = fails(&r.root, &["worktree", "add", "made/../dl/x", "-b", "y"]);
    assert!(refused.contains("does not exist"), "{refused}");
    assert!(!r.root.join("made").exists());
    assert!(!r.root.join(".baros/refs/x").exists());
    assert!(!r.root.join(".baros/refs/heads/y").exists());
}

#[cfg(unix)]
#[test]
fn a_link_reached_after_dot_dot_is_followed_before_anything_is_made() {
    let r = committed();
    std::os::unix::fs::symlink(".baros/refs", r.root.join("refs-link")).unwrap();
    let refused = fails(
        &r.root,
        &["worktree", "add", "nothing/../refs-link/x", "-b", "y"],
    );
    assert!(
        refused.contains("inside the repository's own directory"),
        "{refused}"
    );
    assert!(!r.root.join("nothing").exists());
    assert!(!r.root.join(".baros/refs/x").exists());
    assert!(!r.root.join(".baros/refs/heads/y").exists());
}
