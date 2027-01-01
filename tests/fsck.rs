mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;

/// A repository with a small file, a checkpoint of several chunks, a tag and a run that
/// reports a metric, so that every kind of object is in it.
fn project() -> Repo {
    let r = repo();
    fs::write(r.root.join("config.yaml"), "lr: 1e-3\n").unwrap();
    fs::write(r.root.join("weights.bin"), noise(6 << 20, 5)).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Baseline"]);
    ok(&r.root, &["tag", "v1"]);
    ok(
        &r.root,
        &[
            "run", "-m", "smoke", "--", "baros", "metric", "loss", "0.5", "--step", "1",
        ],
    );
    r
}

fn object(root: &Path, id: &str) -> PathBuf {
    root.join(".baros/objects").join(&id[..2]).join(&id[2..])
}

fn main_commit(root: &Path) -> String {
    let text = fs::read_to_string(root.join(".baros/refs/heads/main")).unwrap();
    text.trim_end().to_owned()
}

fn main_tree(root: &Path) -> String {
    let commit = fs::read_to_string(object(root, &main_commit(root))).unwrap();
    let tree = commit.lines().find_map(|l| l.strip_prefix("tree "));
    tree.unwrap().to_owned()
}

fn weights_list(root: &Path) -> String {
    let tree = fs::read_to_string(object(root, &main_tree(root))).unwrap();
    let entry = tree.lines().find(|l| l.ends_with(" weights.bin")).unwrap();
    entry.split(' ').nth(2).unwrap().to_owned()
}

/// The `n`th chunk of the checkpoint main names.
fn weights_chunk(root: &Path, n: usize) -> String {
    let list = fs::read_to_string(object(root, &weights_list(root))).unwrap();
    let line = list.lines().nth(n + 1).unwrap();
    line.split(' ').next().unwrap().to_owned()
}

/// What fsck prints about a repository it finds damaged.
fn damage(root: &Path, args: &[&str]) -> String {
    let out = baros(root, args);
    assert!(!out.status.success(), "fsck found nothing wrong");
    assert!(String::from_utf8_lossy(&out.stderr).contains("error: found "));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_clean_repository_is_one_line() {
    let r = project();
    let out = ok(&r.root, &["fsck"]);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.starts_with("checked 3 refs, "), "{out}");
    assert!(out.contains("6.0 MiB of file contents"), "{out}");
}

#[test]
fn a_flipped_byte_in_a_chunk_is_corruption() {
    let r = project();
    let chunk = weights_chunk(&r.root, 0);
    let path = object(&r.root, &chunk);
    let mut bytes = fs::read(&path).unwrap();
    bytes[1000] ^= 1;
    fs::write(&path, bytes).unwrap();
    let out = damage(&r.root, &["fsck"]);
    assert!(
        out.contains(&format!(
            "refs/heads/main: weights.bin: chunk {chunk} is corrupt: its bytes no longer match its hash"
        )),
        "{out}"
    );
    assert_eq!(out.lines().count(), 2, "{out}");
}

#[test]
fn a_missing_list_is_reported_once() {
    let r = project();
    let list = weights_list(&r.root);
    fs::remove_file(object(&r.root, &list)).unwrap();
    let out = damage(&r.root, &["fsck"]);
    assert!(
        out.contains(&format!(
            "refs/heads/main: weights.bin: list {list} is missing"
        )),
        "{out}"
    );
    assert_eq!(out.lines().count(), 2, "{out}");
}

#[test]
fn a_chunk_that_is_no_regular_file_is_not_read() {
    let r = project();
    let zero = object(&r.root, &weights_chunk(&r.root, 0));
    fs::remove_file(&zero).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
    let fifo = object(&r.root, &weights_chunk(&r.root, 1));
    fs::remove_file(&fifo).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    assert!(made.unwrap().success());
    let out = damage(&r.root, &["fsck"]);
    let refused = ": cannot be read: it is not a regular file";
    assert_eq!(out.matches(refused).count(), 2, "{out}");
}

#[test]
fn a_ref_directory_that_cannot_be_listed_leaves_the_rest_checked() {
    use std::os::unix::fs::PermissionsExt;
    let r = project();
    let team = r.root.join(".baros/refs/heads/team");
    fs::create_dir(&team).unwrap();
    fs::write(team.join("x"), format!("{}\n", main_commit(&r.root))).unwrap();
    fs::set_permissions(&team, fs::Permissions::from_mode(0o000)).unwrap();
    let listable = fs::read_dir(&team).is_ok();
    let out = baros(&r.root, &["fsck"]);
    fs::set_permissions(&team, fs::Permissions::from_mode(0o755)).unwrap();
    if listable {
        eprintln!("skipped: permissions do not apply to this user");
        return;
    }
    assert!(!out.status.success());
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(out.contains("cannot list refs/heads/team: "), "{out}");
    assert!(out.contains("checked 3 refs, "), "{out}");
}

#[test]
fn a_chunk_only_a_branch_reaches_is_missing_though_a_remote_is_configured() {
    let r = repo();
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared").display().to_string();
    ok(&r.root, &["remote", "add", "origin", &shared]);
    fs::write(r.root.join("weights.bin"), noise(6 << 20, 5)).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Step 1000"]);
    let first = weights_chunk(&r.root, 0);
    fs::write(r.root.join("weights.bin"), noise(6 << 20, 6)).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Step 2000"]);

    fs::remove_file(object(&r.root, &first)).unwrap();
    let out = damage(&r.root, &["fsck"]);
    assert!(
        out.contains(&format!(
            "refs/heads/main: weights.bin: chunk {first} is missing"
        )),
        "{out}"
    );
    assert!(!out.contains("not stored here"), "{out}");
}

#[test]
fn a_truncated_commit_is_corruption() {
    let r = project();
    let commit = main_commit(&r.root);
    let path = object(&r.root, &commit);
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    let out = damage(&r.root, &["fsck"]);
    assert!(
        out.contains(&format!("refs/heads/main: commit {commit} is corrupt")),
        "{out}"
    );
}

#[test]
fn refs_that_name_a_missing_object_or_no_commit() {
    let r = project();
    let ghost = "ab".repeat(32);
    let tree = main_tree(&r.root);
    let refs = r.root.join(".baros/refs");
    fs::write(refs.join("heads/ghost"), format!("{ghost}\n")).unwrap();
    fs::write(refs.join("tags/odd"), format!("{tree}\n")).unwrap();
    fs::write(refs.join("tags/torn"), "ab\n").unwrap();
    let out = damage(&r.root, &["fsck"]);
    for problem in [
        format!("refs/heads/ghost: commit {ghost} is missing"),
        format!("refs/tags/odd: commit {tree} does not decode: "),
        "refs/tags/torn is corrupt".to_owned(),
    ] {
        assert!(out.contains(&problem), "{problem:?} in {out}");
    }
}

#[test]
fn chunks_a_fetch_left_on_the_remote_are_not_downloaded() {
    let r = project();
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared").display().to_string();
    ok(&r.root, &["remote", "add", "origin", &shared]);
    ok(&r.root, &["push"]);
    ok(dir.path(), &["clone", &shared, "bo"]);
    fs::write(r.root.join("weights.bin"), noise(6 << 20, 6)).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Step 2000"]);
    ok(&r.root, &["push"]);

    let bo = dir.path().join("bo");
    ok(&bo, &["fetch"]);
    let out = ok(&bo, &["fsck"]);
    assert!(out.contains("\nnot stored here: "), "{out}");
    let full = damage(&bo, &["fsck", "--full"]);
    assert!(
        full.contains("refs/remotes/origin/main: weights.bin: chunk "),
        "{full}"
    );

    let config = blake3::hash(b"lr: 1e-3\n").to_hex().to_string();
    let weights = weights_chunk(&bo, 0);
    fs::remove_file(object(&bo, &config)).unwrap();
    fs::remove_file(object(&bo, &weights)).unwrap();
    let out = damage(&bo, &["fsck"]);
    for chunk in [
        format!("config.yaml: chunk {config}"),
        format!("weights.bin: chunk {weights}"),
    ] {
        let problem = format!("refs/heads/main: {chunk} is missing");
        assert!(out.contains(&problem), "{problem:?} in {out}");
    }
}
