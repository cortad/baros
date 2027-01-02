mod common;

use std::fs;
use std::path::Path;

use common::*;

const TRAIN: &str =
    "mkdir -p out && head -c 400000 /dev/urandom > out/model.bin && baros metric loss \"$1\"\n";

/// Runs the training script once with `loss`, returning the run's id and the model it kept.
fn train(root: &Path, loss: &str) -> (String, Vec<u8>) {
    let said = said(root, &["run", "-o", "out", "--", "sh", "train.sh", loss]);
    let id = said
        .lines()
        .find_map(|line| line.strip_prefix("run ")?.split(' ').next())
        .unwrap()
        .to_owned();
    (id, fs::read(root.join("out/model.bin")).unwrap())
}

fn run_ids(root: &Path) -> Vec<String> {
    let mut ids: Vec<String> = ok(root, &["runs"])
        .lines()
        .map(|line| line.split(' ').next().unwrap().to_owned())
        .collect();
    ids.sort();
    ids
}

fn project_with_runs(losses: &[&str]) -> (Repo, Vec<(String, Vec<u8>)>) {
    let r = repo();
    fs::write(r.root.join("train.sh"), TRAIN).unwrap();
    ok(&r.root, &["add", "train.sh"]);
    ok(&r.root, &["commit", "-m", "Training script"]);
    let runs = losses.iter().map(|loss| train(&r.root, loss)).collect();
    (r, runs)
}

/// Checks out every run in `runs` and compares the model it kept.
fn check_out_each(root: &Path, runs: &[&(String, Vec<u8>)]) {
    for (id, model) in runs {
        ok(root, &["checkout", "-f", id]);
        assert!(
            fs::read(root.join("out/model.bin")).unwrap() == *model,
            "run {id}"
        );
    }
}

#[test]
fn a_dry_run_deletes_nothing_and_apply_keeps_the_newest_and_the_best() {
    let (r, runs) = project_with_runs(&["0.5", "0.1", "0.4", "0.3", "0.2"]);
    let before = objects(&r.root);
    let rule = ["gc", "--keep-last", "2", "--keep-best", "loss"];

    let shown = said(&r.root, &rule);
    for gone in [&runs[0].0, &runs[2].0] {
        assert!(
            shown.contains(&format!("would delete run {gone}")),
            "{shown}"
        );
    }
    assert!(
        shown.contains(&format!("keeping run {}: smallest loss", runs[1].0)),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("keeping run {}: one of the last 2", runs[4].0)),
        "{shown}"
    );
    assert!(
        shown.contains("nothing was deleted; run again with --apply"),
        "{shown}"
    );
    assert_eq!(objects(&r.root), before);
    assert_eq!(run_ids(&r.root).len(), 5);

    let applied = said(&r.root, &[&rule[..], &["--apply"]].concat());
    assert!(
        applied.contains(&format!("deleted run {}", runs[0].0)),
        "{applied}"
    );
    let mut left: Vec<String> = [1, 3, 4].map(|i| runs[i].0.clone()).to_vec();
    left.sort();
    assert_eq!(run_ids(&r.root), left);
    assert!(objects(&r.root) < before);

    check_out_each(&r.root, &[&runs[1], &runs[3], &runs[4]]);
    let refused = fails(&r.root, &["checkout", "-f", &runs[0].0]);
    assert!(!refused.is_empty());
    let again = said(&r.root, &rule);
    assert!(again.contains("would delete 0 objects"), "{again}");
}

#[test]
fn without_a_rule_gc_deletes_only_what_nothing_reaches() {
    let (r, runs) = project_with_runs(&["0.3", "0.2"]);
    ok(&r.root, &["runs", "--delete", &runs[0].0]);
    let before = objects(&r.root);
    let applied = said(&r.root, &["gc", "--apply"]);
    assert!(!applied.contains("run "), "{applied}");
    assert!(objects(&r.root) < before);
    assert_eq!(run_ids(&r.root), [runs[1].0.clone()]);
    check_out_each(&r.root, &[&runs[1]]);
    assert!(said(&r.root, &["gc"]).contains("would delete 0 objects"));
}

/// A 3 MiB checkpoint of fp32 weights in which every weight moves a little each version.
fn checkpoint(version: u32) -> Vec<u8> {
    (0..3 << 18)
        .flat_map(|i| {
            let x = i as f32;
            let w = (x * 0.618).sin() * 0.05 + version as f32 * (x * 1.7).cos() * 2e-4;
            w.to_le_bytes()
        })
        .collect()
}

fn deltas(root: &Path) -> usize {
    fs::read_dir(root.join(".baros/objects"))
        .unwrap()
        .flat_map(|d| fs::read_dir(d.unwrap().path()).unwrap())
        .filter(|f| {
            f.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|e| e == "delta")
        })
        .count()
}

#[test]
fn chunks_whose_delta_base_goes_are_stored_whole_first() {
    let r = repo();
    for version in 0..8 {
        fs::write(r.root.join("model.safetensors"), checkpoint(version)).unwrap();
        ok(&r.root, &["add", "model.safetensors"]);
    }
    ok(&r.root, &["commit", "-m", "Step 7"]);
    assert!(deltas(&r.root) > 0);

    let shown = said(&r.root, &["gc"]);
    assert!(shown.contains("would store"), "{shown}");
    said(&r.root, &["gc", "--apply"]);
    assert_eq!(
        deltas(&r.root),
        0,
        "step 7 was a delta of step 6, which is gone"
    );
    ok(
        &r.root,
        &["worktree", "add", "../check", "-b", "check", "main"],
    );
    let check = r.root.parent().unwrap().join("check");
    assert!(fs::read(check.join("model.safetensors")).unwrap() == checkpoint(7));
    assert_eq!(ok(&r.root, &["status", "-s"]), "");

    fs::write(r.root.join("model.safetensors"), checkpoint(8)).unwrap();
    ok(&r.root, &["add", "model.safetensors"]);
    ok(&r.root, &["commit", "-m", "Step 8"]);
    assert!(
        deltas(&r.root) > 0,
        "step 8 is a delta of step 7, which stays"
    );
    let again = said(&r.root, &["gc"]);
    assert!(
        again.contains("would delete 0 objects") && !again.contains("would store"),
        "{again}"
    );
}

#[test]
fn what_an_index_or_another_working_tree_reaches_stays() {
    let r = repo();
    fs::write(r.root.join("a.txt"), "first\n").unwrap();
    ok(&r.root, &["add", "a.txt"]);
    ok(&r.root, &["commit", "-m", "First"]);
    ok(&r.root, &["branch", "tmp"]);
    ok(&r.root, &["worktree", "add", "../side", "tmp"]);
    let side = r.root.parent().unwrap().join("side");
    fs::write(side.join("b.bin"), noise(300 << 10, 3)).unwrap();
    ok(&side, &["add", "b.bin"]);
    ok(&side, &["commit", "-m", "Only on tmp"]);
    let detached = ok(&side, &["log", "--oneline", "-n", "1"]);
    let detached = detached.split(' ').next().unwrap();
    ok(&side, &["checkout", detached]);
    ok(&r.root, &["branch", "-d", "tmp"]);
    fs::write(r.root.join("staged.bin"), noise(300 << 10, 4)).unwrap();
    ok(&r.root, &["add", "staged.bin"]);

    said(&r.root, &["gc", "--apply"]);
    ok(&r.root, &["commit", "-m", "Staged before gc"]);
    ok(
        &r.root,
        &["worktree", "add", "../again", "-b", "again", "main"],
    );
    let again = r.root.parent().unwrap().join("again");
    assert_eq!(
        fs::read(again.join("staged.bin")).unwrap(),
        noise(300 << 10, 4)
    );
    ok(&r.root, &["worktree", "add", "../back", detached]);
    let back = r.root.parent().unwrap().join("back");
    assert_eq!(fs::read(back.join("b.bin")).unwrap(), noise(300 << 10, 3));
}

#[test]
fn gc_stops_while_another_command_uses_the_repository() {
    let r = repo();
    fs::write(r.root.join("a.txt"), "a\n").unwrap();
    ok(&r.root, &["add", "a.txt"]);
    ok(&r.root, &["commit", "-m", "First"]);
    let out = baros(&r.root, &["run", "--", "baros", "gc", "--apply"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("gc runs only while nothing else does"),
        "{said}"
    );
    assert_eq!(ok(&r.root, &["runs"]).lines().count(), 1);
}

#[test]
fn a_user_who_can_only_read_the_repository_still_reads_it() {
    use std::os::unix::fs::PermissionsExt;

    let r = repo();
    fs::write(r.root.join("a.txt"), "a\n").unwrap();
    ok(&r.root, &["add", "a.txt"]);
    ok(&r.root, &["commit", "-m", "First"]);
    let dir = r.root.join(".baros");
    fs::remove_file(dir.join("gc.lock")).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let out = baros(&r.root, &["log", "--oneline"]);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("First"));
}

fn remote_keys(shared: &Path, prefix: &str) -> Vec<String> {
    let mut keys: Vec<String> = fs::read_dir(shared.join(prefix))
        .map(|entries| {
            entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    keys.sort();
    keys
}

fn remote_objects(shared: &Path) -> usize {
    fs::read_dir(shared.join("objects"))
        .unwrap()
        .map(|d| fs::read_dir(d.unwrap().path()).unwrap().count())
        .sum()
}

#[test]
fn gc_on_a_remote_deletes_runs_there_for_good() {
    let (r, runs) = project_with_runs(&["0.3", "0.2", "0.1"]);
    let ana = &r.root;
    let shared = ana.parent().unwrap().join("shared");
    ok(ana, &["remote", "add", "origin", shared.to_str().unwrap()]);
    ok(ana, &["push"]);
    ok(
        ana.parent().unwrap(),
        &["clone", shared.to_str().unwrap(), "bo"],
    );
    let bo = ana.parent().unwrap().join("bo");
    let before = remote_objects(&shared);

    let shown = said(ana, &["gc", "--remote", "origin", "--keep-last", "1"]);
    assert!(
        shown.contains(&format!("would delete on origin run {}", runs[0].0)),
        "{shown}"
    );
    assert_eq!(remote_objects(&shared), before);
    assert!(!shared.join("gc").exists(), "a dry run takes no lease");

    said(
        ana,
        &["gc", "--remote", "origin", "--keep-last", "1", "--apply"],
    );
    assert_eq!(remote_keys(&shared, "refs/runs"), [runs[2].0.clone()]);
    let mut deleted = vec![runs[0].0.clone(), runs[1].0.clone()];
    deleted.sort();
    assert_eq!(remote_keys(&shared, "deleted/runs"), deleted);
    assert!(remote_objects(&shared) < before);
    assert_eq!(fs::read(shared.join("gc")).unwrap(), b"idle 1\n");

    let pushed = said(&bo, &["push"]);
    assert!(
        pushed.contains("deleted on the remote, not sent"),
        "{pushed}"
    );
    assert_eq!(remote_keys(&shared, "refs/runs"), [runs[2].0.clone()]);
    let fetched = said(&bo, &["fetch"]);
    assert!(
        fetched.contains("deleted on the remote, still here"),
        "{fetched}"
    );

    ok(
        ana.parent().unwrap(),
        &["clone", shared.to_str().unwrap(), "carl"],
    );
    let carl = ana.parent().unwrap().join("carl");
    assert_eq!(run_ids(&carl), [runs[2].0.clone()]);
    check_out_each(&carl, &[&runs[2]]);
    let again = said(ana, &["gc", "--remote", "origin"]);
    assert!(
        again.contains("would delete 0 objects on origin"),
        "{again}"
    );
}

#[test]
fn a_push_waits_out_a_gc_lease_and_take_over_frees_a_stopped_one() {
    let (_dir, ana, _bo, shared) = remote_pair();
    let shared = Path::new(&shared);
    fs::write(shared.join("gc"), "running 1 1767225600000 gpu-7\n").unwrap();
    fs::write(ana.join("config.yaml"), "lr: 3e-4\n").unwrap();
    ok(&ana, &["add", "."]);
    ok(&ana, &["commit", "-m", "Lower lr"]);

    let refused = fails(&ana, &["push"]);
    assert!(
        refused.contains("a gc started on gpu-7 at 2026-01-01 00:00 UTC"),
        "{refused}"
    );
    let held = fails(&ana, &["gc", "--remote", "origin", "--apply"]);
    assert!(held.contains("--take-over"), "{held}");
    said(
        &ana,
        &["gc", "--remote", "origin", "--apply", "--take-over"],
    );
    assert_eq!(fs::read(shared.join("gc")).unwrap(), b"idle 2\n");
    said(&ana, &["push"]);

    fs::write(shared.join("gc"), "idle x\n").unwrap();
    let corrupt = fails(&ana, &["push"]);
    assert!(corrupt.contains("gc lease is corrupt"), "{corrupt}");
    assert!(corrupt.contains("--take-over"), "{corrupt}");
    fails(&ana, &["gc", "--remote", "origin", "--apply"]);
    said(
        &ana,
        &["gc", "--remote", "origin", "--apply", "--take-over"],
    );
    assert_eq!(fs::read(shared.join("gc")).unwrap(), b"idle 1\n");
    said(&ana, &["push"]);
}
