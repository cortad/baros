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
    let list = fs::read_to_string(object(&r.root, &weights_list(&r.root))).unwrap();
    let chunk = list.lines().nth(1).unwrap().split(' ').next().unwrap();
    let path = object(&r.root, chunk);
    let mut bytes = fs::read(&path).unwrap();
    bytes[1000] ^= 1;
    fs::write(&path, bytes).unwrap();
    let out = damage(&r.root, &["fsck"]);
    assert!(
        out.contains(&format!(
            "refs/heads/main: chunk {chunk} is corrupt: its bytes no longer match its hash"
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
        out.contains(&format!("refs/heads/main: list {list} is missing")),
        "{out}"
    );
    assert_eq!(out.lines().count(), 2, "{out}");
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
    assert!(out.contains(" not downloaded: "), "{out}");
    let full = damage(&bo, &["fsck", "--full"]);
    assert!(full.contains("refs/remotes/origin/main: chunk "), "{full}");

    let config = blake3::hash(b"lr: 1e-3\n").to_hex().to_string();
    fs::remove_file(object(&bo, &config)).unwrap();
    let out = damage(&bo, &["fsck"]);
    assert!(
        out.contains(&format!("refs/heads/main: chunk {config} is missing")),
        "{out}"
    );
}
