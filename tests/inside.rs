//! A directory remote inside a working tree: never tracked, never rewritten by a checkout.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use common::*;

fn committed(root: &Path) {
    fs::write(root.join("f"), "A\n").unwrap();
    ok(root, &["add", "."]);
    ok(root, &["commit", "-m", "A"]);
}

#[test]
fn a_remote_inside_the_working_tree_is_refused() {
    let r = repo();
    committed(&r.root);
    symlink(&r.root, r.root.parent().unwrap().join("link")).unwrap();
    for url in ["rem", "./sub/../rem", "../link/rem", ".baros/rem"] {
        let err = fails(&r.root, &["remote", "add", "o", url]);
        assert!(err.contains("is inside this working tree"), "{url}: {err}");
    }
    assert!(!r.root.join("rem").exists() && !r.root.join("sub").exists());
    assert_eq!(ok(&r.root, &["remote"]), "");
    ok(&r.root, &["remote", "add", "o", "../outside"]);
    ok(&r.root, &["push", "o"]);
}

#[test]
fn a_remote_another_repository_made_inside_is_never_tracked() {
    let r = repo();
    committed(&r.root);
    let other = r.root.parent().unwrap().join("other");
    fs::create_dir(&other).unwrap();
    ok(&other, &["init"]);
    fs::write(other.join("g"), "G\n").unwrap();
    ok(&other, &["add", "."]);
    ok(&other, &["commit", "-m", "G"]);
    let rem = r.root.join("rem").display().to_string();
    ok(&other, &["remote", "add", "o", &rem]);
    ok(&other, &["push", "o"]);

    assert_eq!(ok(&r.root, &["status", "-s"]), "");
    let err = fails(&r.root, &["add", "rem/baros"]);
    assert!(err.contains("is in the remote at rem"), "{err}");
    fs::write(r.root.join("f"), "B\n").unwrap();
    ok(&r.root, &["add", "."]);
    assert_eq!(ok(&r.root, &["status", "-s"]), "M  f\n");
    ok(&r.root, &["commit", "-m", "B"]);
    ok(&r.root, &["checkout", "--force", "HEAD~1"]);
    ok(r.root.parent().unwrap(), &["clone", &rem, "copy"]);
    assert_eq!(
        fs::read_to_string(r.root.parent().unwrap().join("copy/g")).unwrap(),
        "G\n"
    );
}

#[test]
fn files_of_a_remote_tracked_before_are_left_alone() {
    let r = repo();
    committed(&r.root);
    fs::create_dir(r.root.join("rem")).unwrap();
    fs::write(r.root.join("rem/notes"), "n\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Notes"]);
    let other = r.root.parent().unwrap().join("other");
    fs::create_dir(&other).unwrap();
    ok(&other, &["init"]);
    committed(&other);
    let rem = r.root.join("rem").display().to_string();
    ok(&other, &["remote", "add", "o", &rem]);
    ok(&other, &["push", "o"]);

    let err = fails(&r.root, &["checkout", "--force", "HEAD~1"]);
    assert!(
        err.contains("rem/notes is in the remote at rem")
            && err.contains("move the remote out of the working tree"),
        "{err}"
    );
    assert!(r.root.join("rem/notes").is_file());
    ok(r.root.parent().unwrap(), &["clone", &rem, "copy"]);

    ok(&r.root, &["add", "."]);
    assert_eq!(ok(&r.root, &["status", "-s"]), "D  rem/notes\n");
    assert!(r.root.join("rem/notes").is_file());
}
