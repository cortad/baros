//! Symbolic links in the working tree: to files, to directories, dangling, in loops and out of
//! the tree. baros tracks none of them, follows none to new files, and never writes through one.

mod common;

use std::fs;
use std::os::unix::fs::symlink;

use common::*;
use tempfile::TempDir;

/// A repository with two real files and every kind of link beside them, and the directory
/// outside the tree that some of the links point into.
fn linked() -> (Repo, TempDir) {
    let r = repo();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), "outside-the-tree\n").unwrap();
    fs::write(r.root.join("real.txt"), "real\n").unwrap();
    fs::create_dir(r.root.join("dir")).unwrap();
    fs::write(r.root.join("dir/a.txt"), "a\n").unwrap();
    symlink("real.txt", r.root.join("to-file")).unwrap();
    symlink("dir", r.root.join("to-dir")).unwrap();
    symlink("nowhere", r.root.join("dangling")).unwrap();
    symlink("loop-b", r.root.join("loop-a")).unwrap();
    symlink("loop-a", r.root.join("loop-b")).unwrap();
    symlink(".", r.root.join("dir/self")).unwrap();
    symlink("..", r.root.join("dir/parent")).unwrap();
    symlink(outside.path(), r.root.join("out")).unwrap();
    symlink(outside.path().join("secret"), r.root.join("out-file")).unwrap();
    (r, outside)
}

const LINKS: [&str; 9] = [
    "to-file",
    "to-dir",
    "dangling",
    "loop-a",
    "loop-b",
    "dir/self",
    "dir/parent",
    "out",
    "out-file",
];

#[test]
fn links_are_left_out_of_status_add_and_commits() {
    let (r, _outside) = linked();
    assert_eq!(
        ok(&r.root, &["status", "-s"]),
        "?? dir/a.txt\n?? real.txt\n"
    );
    assert!(said(&r.root, &["add", "."]).contains("staged 2 files"));
    ok(&r.root, &["commit", "-m", "Files and links"]);
    let show = ok(&r.root, &["show"]);
    let files: Vec<&str> = show.lines().filter(|l| l.starts_with("A ")).collect();
    assert_eq!(files.len(), 2, "{show}");
    assert_eq!(
        objects_holding(&r.root.join(".baros"), b"outside-the-tree"),
        0
    );
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
}

#[test]
fn a_link_named_to_add_is_refused_as_a_link() {
    let (r, _outside) = linked();
    for link in LINKS {
        let err = fails(&r.root, &["add", link]);
        assert!(
            err.contains(&format!("{link} is a symbolic link")),
            "{link}: {err}"
        );
    }
    assert_eq!(
        ok(&r.root, &["status", "-s"]),
        "?? dir/a.txt\n?? real.txt\n"
    );
}

#[test]
fn a_file_under_a_linked_directory_is_refused_for_the_link() {
    let (r, _outside) = linked();
    for (path, link) in [
        ("to-dir/a.txt", "to-dir"),
        ("out/secret", "out"),
        ("dir/self/a.txt", "dir/self"),
    ] {
        let err = fails(&r.root, &["add", path]);
        assert!(
            err.contains(&format!("{path} is under {link}, a symbolic link")),
            "{path}: {err}"
        );
    }
    assert_eq!(
        objects_holding(&r.root.join(".baros"), b"outside-the-tree"),
        0
    );
}

#[test]
fn a_run_output_that_is_a_link_is_named_in_the_warning() {
    let (r, outside) = linked();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Files"]);
    for (output, why) in [
        ("out", "out is a symbolic link"),
        ("out-file", "out-file is a symbolic link"),
        ("out/secret", "out/secret is under out, a symbolic link"),
    ] {
        let err = said(&r.root, &["run", "-o", output, "--", "true"]);
        assert!(
            err.contains("recorded without its outputs") && err.contains(why),
            "{output}: {err}"
        );
    }
    assert_eq!(
        objects_holding(&r.root.join(".baros"), b"outside-the-tree"),
        0
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("secret")).unwrap(),
        "outside-the-tree\n"
    );
}

#[test]
fn checkout_replaces_a_link_in_place_of_a_tracked_file_and_writes_nothing_through_it() {
    let r = repo();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("weights.bin");
    fs::write(&target, "outside-the-tree\n").unwrap();
    fs::write(r.root.join("model.bin"), "v1\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Model"]);

    fs::remove_file(r.root.join("model.bin")).unwrap();
    symlink(&target, r.root.join("model.bin")).unwrap();
    assert_eq!(ok(&r.root, &["status", "-s"]), " D model.bin\n");
    assert!(fails(&r.root, &["checkout", "main"]).contains("--force"));
    ok(&r.root, &["checkout", "--force", "main"]);
    let model = r.root.join("model.bin");
    assert!(!fs::symlink_metadata(&model).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&model).unwrap(), "v1\n");
    assert_eq!(fs::read_to_string(&target).unwrap(), "outside-the-tree\n");
}

#[test]
fn links_survive_switching_branches() {
    let (r, outside) = linked();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Files"]);
    ok(&r.root, &["switch", "-c", "empty"]);
    fs::remove_file(r.root.join("real.txt")).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "No real.txt"]);
    ok(&r.root, &["switch", "main"]);
    for link in LINKS {
        assert!(
            fs::symlink_metadata(r.root.join(link))
                .unwrap()
                .is_symlink(),
            "{link}"
        );
    }
    assert_eq!(
        fs::read_to_string(r.root.join("to-file")).unwrap(),
        "real\n"
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("secret")).unwrap(),
        "outside-the-tree\n"
    );
    assert!(!outside.path().join("real.txt").exists());
}
