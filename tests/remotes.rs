mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;

#[test]
fn clone_checks_out_the_files() {
    let (_dir, ana, bo, _) = remote_pair();
    assert_eq!(
        fs::read(bo.join("weights.bin")).unwrap(),
        fs::read(ana.join("weights.bin")).unwrap()
    );
    assert!(ok(&bo, &["log", "--oneline"]).contains("Baseline"));
}

#[test]
fn a_stale_push_is_refused_and_pull_merges_other_files() {
    let (_dir, ana, bo, _) = remote_pair();
    fs::write(bo.join("batch.yaml"), "batch: 64\n").unwrap();
    ok(&bo, &["add", "batch.yaml"]);
    ok(&bo, &["commit", "-m", "Batch size"]);
    ok(&bo, &["push"]);

    fs::write(ana.join("config.yaml"), "lr: 3e-4\n").unwrap();
    ok(&ana, &["add", "config.yaml"]);
    ok(&ana, &["commit", "-m", "Learning rate"]);
    assert!(fails(&ana, &["push"]).contains("baros pull"));
    ok(&ana, &["pull"]);
    ok(&ana, &["push"]);
    assert_eq!(
        fs::read_to_string(ana.join("batch.yaml")).unwrap(),
        "batch: 64\n"
    );

    ok(&bo, &["pull"]);
    assert_eq!(
        fs::read_to_string(bo.join("config.yaml")).unwrap(),
        "lr: 3e-4\n"
    );
}

#[test]
fn pull_with_local_changes_says_how_to_go_on() {
    let (_dir, ana, bo, _) = remote_pair();
    fs::write(bo.join("batch.yaml"), "batch: 64\n").unwrap();
    ok(&bo, &["add", "batch.yaml"]);
    ok(&bo, &["commit", "-m", "Batch size"]);
    ok(&bo, &["push"]);
    fs::write(ana.join("config.yaml"), "lr: 5e-4\n").unwrap();
    let err = fails(&ana, &["pull"]);
    assert!(
        err.contains("baros status") && !err.contains("--force"),
        "{err}"
    );
}

#[test]
fn pull_works_with_a_linked_dataset_directory() {
    let (_dir, ana, bo, _) = remote_pair();
    fs::create_dir(ana.join("data")).unwrap();
    fs::write(ana.join("data/train.bin"), "v1").unwrap();
    ok(&ana, &["add", "data"]);
    ok(&ana, &["commit", "-m", "Data"]);
    ok(&ana, &["push"]);
    ok(&bo, &["pull"]);
    let big = tempfile::tempdir().unwrap();
    fs::rename(bo.join("data"), big.path().join("data")).unwrap();
    std::os::unix::fs::symlink(big.path().join("data"), bo.join("data")).unwrap();
    fs::write(ana.join("config.yaml"), "lr: 7e-4\n").unwrap();
    ok(&ana, &["add", "config.yaml"]);
    ok(&ana, &["commit", "-m", "Rate"]);
    ok(&ana, &["push"]);
    ok(&bo, &["pull"]);
    assert_eq!(
        fs::read_to_string(bo.join("config.yaml")).unwrap(),
        "lr: 7e-4\n"
    );
    assert_eq!(
        fs::read_to_string(big.path().join("data/train.bin")).unwrap(),
        "v1"
    );
}

#[test]
fn conflicting_changes_need_a_side() {
    let (_dir, ana, bo, _) = remote_pair();
    fs::write(bo.join("config.yaml"), "lr: 1e-2\n").unwrap();
    ok(&bo, &["add", "config.yaml"]);
    ok(&bo, &["commit", "-m", "Bo's rate"]);
    ok(&bo, &["push"]);
    fs::write(ana.join("config.yaml"), "lr: 1e-4\n").unwrap();
    ok(&ana, &["add", "config.yaml"]);
    ok(&ana, &["commit", "-m", "Ana's rate"]);
    assert!(fails(&ana, &["pull"]).contains("--prefer"));
    assert_eq!(
        fs::read_to_string(ana.join("config.yaml")).unwrap(),
        "lr: 1e-4\n"
    );
    ok(&ana, &["pull", "--prefer", "theirs"]);
    assert_eq!(
        fs::read_to_string(ana.join("config.yaml")).unwrap(),
        "lr: 1e-2\n"
    );
}

#[test]
fn history_without_contents_pushes_whole_files_to_another_remote() {
    let (dir, ana, _, shared) = remote_pair();
    let weights = fs::read(ana.join("weights.bin")).unwrap();
    let dave = dir.path().join("dave");
    fs::create_dir(&dave).unwrap();
    ok(&dave, &["init"]);
    ok(&dave, &["remote", "add", "origin", &shared]);
    ok(&dave, &["fetch"]);
    ok(&dave, &["branch", "release", "origin/main"]);
    let mirror = dir.path().join("mirror").display().to_string();
    ok(&dave, &["remote", "add", "mirror", &mirror]);
    ok(&dave, &["push", "mirror", "release"]);
    ok(dir.path(), &["clone", &mirror, "from-mirror"]);
    assert_eq!(
        fs::read(dir.path().join("from-mirror/weights.bin")).unwrap(),
        weights
    );
    assert!(
        fails(&dave, &["config", "remote.origin.url", "/elsewhere"]).contains("baros remote add")
    );
}

#[test]
fn runs_travel_with_push_and_fetch() {
    let (_dir, ana, bo, _) = remote_pair();
    ok(
        &ana,
        &["run", "-m", "eval", "--", "baros", "metric", "acc", "0.91"],
    );
    ok(&ana, &["push"]);
    ok(&bo, &["fetch"]);
    assert!(ok(&bo, &["runs"]).contains("acc 0.91"));
}

#[test]
fn concurrent_pushes_lose_nothing() {
    let (dir, ana, _, shared) = remote_pair();
    let clones: Vec<PathBuf> = (0..6)
        .map(|i| {
            let name = format!("agent{i}");
            ok(dir.path(), &["clone", &shared, &name]);
            let path = dir.path().join(&name);
            ok(&path, &["switch", "-c", &format!("agent{i}/try")]);
            fs::write(path.join(format!("note{i}.txt")), format!("{i}\n")).unwrap();
            ok(&path, &["add", "."]);
            ok(&path, &["commit", "-m", &format!("Try {i}")]);
            path
        })
        .collect();
    let handles: Vec<_> = clones
        .iter()
        .cloned()
        .map(|path| {
            std::thread::spawn(move || {
                let run = baros(
                    &path,
                    &["run", "-m", "score", "--", "baros", "metric", "score", "1"],
                );
                assert!(run.status.success());
                let push = baros(&path, &["push"]);
                assert!(
                    push.status.success(),
                    "{}",
                    String::from_utf8_lossy(&push.stderr)
                );
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    ok(&ana, &["fetch"]);
    assert_eq!(ok(&ana, &["runs"]).lines().count(), 6);
    let tracking = fs::read_dir(ana.join(".baros/refs/remotes/origin"))
        .unwrap()
        .count();
    assert_eq!(tracking, 7);
}

#[test]
fn a_hostile_remote_cannot_write_outside_the_tree() {
    for name in [
        "../escaped.txt",
        ".GIT",
        ".Baros",
        ".g\u{200c}it",
        ".baro\u{17f}",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("shared");
        let victim = dir.path().join("victim");
        fs::create_dir(&victim).unwrap();
        ok(&victim, &["init"]);
        let store = |bytes: &[u8]| {
            let id = blake3::hash(bytes).to_hex().to_string();
            let path = shared.join("objects").join(&id[..2]).join(&id[2..]);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
            id
        };
        let chunk = store(b"owned\n");
        let tree = store(format!("tree\n- blob {chunk} 6 {name}\n").as_bytes());
        let commit =
            store(format!("commit\ntree {tree}\nauthor Eve <eve@example.com> 0\n\nx\n").as_bytes());
        fs::create_dir_all(shared.join("refs/heads")).unwrap();
        fs::write(shared.join("refs/heads/main"), format!("{commit}\n")).unwrap();
        ok(
            &victim,
            &["remote", "add", "origin", &shared.display().to_string()],
        );
        assert!(
            fails(&victim, &["pull"]).contains("unsafe path"),
            "{name:?}"
        );
        assert!(!dir.path().join("escaped.txt").exists());
        assert_eq!(
            fs::read_to_string(victim.join(".baros/HEAD")).unwrap(),
            "ref: refs/heads/main\n"
        );
    }
}

#[test]
fn racing_pushes_to_one_branch_lose_no_commit() {
    let (dir, _ana, _, shared) = remote_pair();
    let agents: Vec<PathBuf> = (0..4)
        .map(|i| {
            let name = format!("racer{i}");
            ok(dir.path(), &["clone", &shared, &name]);
            let path = dir.path().join(&name);
            fs::write(path.join(format!("result{i}.txt")), format!("{i}\n")).unwrap();
            ok(&path, &["add", "."]);
            ok(&path, &["commit", "-m", &format!("Result {i}")]);
            path
        })
        .collect();
    let handles: Vec<_> = agents
        .iter()
        .cloned()
        .map(|path| {
            std::thread::spawn(move || {
                for _ in 0..20 {
                    if baros(&path, &["push"]).status.success() {
                        return;
                    }
                    let pull = baros(&path, &["pull"]);
                    assert!(
                        pull.status.success(),
                        "{}",
                        String::from_utf8_lossy(&pull.stderr)
                    );
                }
                panic!("push never went through");
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let check = dir.path().join("check");
    ok(dir.path(), &["clone", &shared, "check"]);
    for i in 0..4 {
        assert_eq!(
            fs::read_to_string(check.join(format!("result{i}.txt"))).unwrap(),
            format!("{i}\n")
        );
    }
}

#[test]
fn a_mistyped_remote_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = fails(
        dir.path(),
        &[
            "clone",
            &dir.path().join("nowhere").display().to_string(),
            "x",
        ],
    );
    assert!(
        out.contains("no baros remote at") && out.contains("check the location"),
        "{out}"
    );
    assert!(!dir.path().join("nowhere").exists());
}

#[test]
fn a_failed_clone_leaves_nothing_and_an_emptied_remote_is_filled_again() {
    let (dir, ana, _, shared) = remote_pair();
    let objects = std::path::Path::new(&shared).join("objects");
    fs::remove_dir_all(&objects).unwrap();
    fs::create_dir(&objects).unwrap();
    fails(dir.path(), &["clone", &shared, "cara"]);
    assert!(!dir.path().join("cara").exists());
    fs::create_dir(dir.path().join("dan")).unwrap();
    fails(dir.path(), &["clone", &shared, "dan"]);
    assert_eq!(fs::read_dir(dir.path().join("dan")).unwrap().count(), 0);

    ok(&ana, &["push"]);
    ok(dir.path(), &["clone", &shared, "cara"]);
    assert_eq!(
        fs::read(dir.path().join("cara/weights.bin")).unwrap(),
        fs::read(ana.join("weights.bin")).unwrap()
    );
}

#[test]
fn a_fetched_tag_never_lands_on_a_local_one_of_another_case() {
    let (_dir, ana, bo, _) = remote_pair();
    ok(&bo, &["tag", "v1"]);
    let before = ok(&bo, &["log", "-n", "1", "--oneline", "v1"]);
    fs::write(ana.join("config.yaml"), "lr: 2e-3\n").unwrap();
    ok(&ana, &["add", "."]);
    ok(&ana, &["commit", "-m", "Second"]);
    ok(&ana, &["tag", "V1"]);
    ok(&ana, &["push"]);
    let err = said(&bo, &["fetch"]);
    assert!(err.contains("skipped refs/tags/V1"), "{err}");
    assert_eq!(ok(&bo, &["log", "-n", "1", "--oneline", "v1"]), before);
}

#[test]
fn a_branch_removed_from_the_remote_gives_way_to_one_inside_its_name() {
    let (dir, ana, bo, shared) = remote_pair();
    ok(&ana, &["switch", "-c", "dev"]);
    ok(&ana, &["push"]);
    ok(&bo, &["fetch"]);
    let dev = fs::read_to_string(bo.join(".baros/refs/remotes/origin/dev")).unwrap();
    let gone = format!(
        "dev: gone from origin, no longer tracked here (was at {})\n",
        &dev[..10]
    );
    fs::remove_file(std::path::Path::new(&shared).join("refs/heads/dev")).unwrap();
    ok(dir.path(), &["clone", &shared, "cara"]);
    let cara = dir.path().join("cara");
    ok(&cara, &["switch", "-c", "dev/x"]);
    ok(&cara, &["push"]);
    let err = said(&bo, &["fetch"]);
    assert!(!err.contains("skipped"), "{err}");
    assert!(err.contains(&gone), "{err}");
    assert!(bo.join(".baros/refs/remotes/origin/dev/x").is_file());
    ok(&ana, &["switch", "main"]);
    assert!(said(&ana, &["pull"]).contains(&gone));
}

/// Writes branch `to` straight into a directory remote, at the commit `from` points to.
#[cfg(target_os = "linux")]
fn copy_branch(shared: &str, from: &str, to: &str) {
    let heads = std::path::Path::new(shared).join("refs/heads");
    let to = heads.join(to);
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::copy(heads.join(from), to).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_main_in_two_cases_stops_a_clone() {
    let (dir, _, _, shared) = remote_pair();
    copy_branch(&shared, "main", "Main");
    let err = fails(dir.path(), &["clone", &shared, "cara"]);
    assert!(
        err.contains("origin has both main and Main; remove one of them from the remote"),
        "{err}"
    );
    assert!(!dir.path().join("cara").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_clone_skips_branches_that_nest_in_another_case() {
    let (dir, _, _, shared) = remote_pair();
    copy_branch(&shared, "main", "dev");
    copy_branch(&shared, "main", "Dev/x");
    let err = said(dir.path(), &["clone", &shared, "cara"]);
    assert!(
        err.contains("skipped refs/remotes/origin/dev: origin has both dev and Dev/x;"),
        "{err}"
    );
    assert!(
        err.contains("skipped refs/remotes/origin/Dev/x: origin has both Dev/x and dev;"),
        "{err}"
    );
    let cara = dir.path().join("cara");
    assert!(ok(&cara, &["status"]).contains("On branch main"));
    assert!(cara.join("weights.bin").exists());
    let tracked = fs::read_dir(cara.join(".baros/refs/remotes/origin"))
        .unwrap()
        .count();
    assert_eq!(tracked, 1);
}

#[test]
fn pull_names_the_remotes_branch_as_git_does() {
    let (_dir, ana, bo, _) = remote_pair();
    fs::write(bo.join("batch.yaml"), "batch: 64\n").unwrap();
    ok(&bo, &["add", "batch.yaml"]);
    ok(&bo, &["commit", "-m", "Batch size"]);
    ok(&bo, &["push"]);

    ok(&ana, &["switch", "-c", "sweep"]);
    ok(&ana, &["pull", "origin", "main"]);
    assert_eq!(
        fs::read_to_string(ana.join("batch.yaml")).unwrap(),
        "batch: 64\n"
    );
    assert!(fails(&ana, &["pull", "origin", "nothing"]).contains("no branch named nothing"));
    assert!(fails(&ana, &["pull", "origin", "../x"]).contains("not a valid name"));
}

/// Stores `bytes` in the directory remote at `shared` under their id, as any writer to it can.
fn plant(shared: &Path, bytes: &[u8]) -> String {
    let id = blake3::hash(bytes).to_hex().to_string();
    let path = shared.join("objects").join(&id[..2]).join(&id[2..]);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    id
}

/// Makes `shared` a remote whose main is one commit of a tree with `entries`, in tree lines.
fn plant_main(shared: &Path, entries: &str) {
    let tree = plant(shared, format!("tree\n{entries}").as_bytes());
    let commit = plant(
        shared,
        format!("commit\ntree {tree}\nauthor Eve <eve@example.com> 0\n\nx\n").as_bytes(),
    );
    fs::create_dir_all(shared.join("refs/heads")).unwrap();
    fs::write(shared.join("refs/heads/main"), format!("{commit}\n")).unwrap();
    fs::write(shared.join("baros"), "baros remote 1\n").unwrap();
}

#[test]
fn a_list_that_repeats_one_chunk_past_any_real_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    let chunk = plant(&shared, b"A");
    let list = format!("list\n{}", format!("{chunk} 1\n").repeat(65_537));
    let list = plant(&shared, list.as_bytes());
    plant_main(&shared, &format!("- list {list} 65537 model.safetensors\n"));
    let out = fails(
        dir.path(),
        &["clone", &shared.display().to_string(), "victim"],
    );
    assert!(out.contains("more than 65536 times"), "{out}");
    assert!(!dir.path().join("victim").exists());
}

#[test]
fn a_checkout_larger_than_the_free_space_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    let chunk = plant(&shared, b"A");
    let list = plant(&shared, format!("list\n{chunk} 1\n{chunk} 1\n").as_bytes());
    // The list does not add up to the size, so only a check made before any list is read
    // refuses this with the sizes.
    plant_main(
        &shared,
        &format!("- list {list} {} model.safetensors\n", 1u64 << 60),
    );
    let out = fails(
        dir.path(),
        &["clone", &shared.display().to_string(), "victim"],
    );
    assert!(
        out.contains("writes 1024 PiB") && out.contains("free"),
        "{out}"
    );
    assert!(!dir.path().join("victim").exists());
}

#[test]
fn a_file_larger_than_its_tree_claims_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    let blob = plant(&shared, &[7; 1000]);
    let entries: String = (0..8).map(|i| format!("- blob {blob} 1 f{i}\n")).collect();
    plant_main(&shared, &entries);
    let out = fails(
        dir.path(),
        &["clone", &shared.display().to_string(), "victim"],
    );
    assert!(out.contains("holds 1000 bytes for a file of 1"), "{out}");
    assert!(!dir.path().join("victim").exists());
}
