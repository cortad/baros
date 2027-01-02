mod common;

use std::fs;

use common::*;

#[test]
fn several_large_files_and_small_ones_check_out_together() {
    let r = repo();
    let write = |seed: u64| {
        for (i, name) in ["a.bin", "b.bin", "c.bin"].iter().enumerate() {
            fs::write(
                r.root.join(name),
                noise(3 << 20, seed * 10 + i as u64 * 1000),
            )
            .unwrap();
        }
        fs::write(r.root.join("notes.txt"), format!("{seed}\n")).unwrap();
        ok(&r.root, &["add", "."]);
        ok(&r.root, &["commit", "-m", &format!("Version {seed}")]);
    };
    write(1);
    write(2);
    ok(&r.root, &["checkout", "HEAD~1"]);
    for (i, name) in ["a.bin", "b.bin", "c.bin"].iter().enumerate() {
        assert_eq!(
            fs::read(r.root.join(name)).unwrap(),
            noise(3 << 20, 10 + i as u64 * 1000)
        );
    }
    assert_eq!(fs::read_to_string(r.root.join("notes.txt")).unwrap(), "1\n");
    assert!(ok(&r.root, &["status", "-s"]).is_empty());
}

#[test]
fn a_different_untracked_file_is_not_overwritten() {
    let r = repo();
    fs::write(r.root.join("config.yaml"), "lr: 1\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    ok(&r.root, &["switch", "-c", "two"]);
    fs::write(r.root.join("notes.txt"), "kept\n").unwrap();
    ok(&r.root, &["add", "notes.txt"]);
    ok(&r.root, &["commit", "-m", "Two"]);
    ok(&r.root, &["switch", "main"]);
    fs::write(r.root.join("notes.txt"), "mine\n").unwrap();
    assert!(fails(&r.root, &["switch", "two"]).contains("move it aside"));
    assert_eq!(
        fs::read_to_string(r.root.join("notes.txt")).unwrap(),
        "mine\n"
    );
}

#[test]
fn checkout_keeps_ignored_files_and_stays_out_of_links() {
    let r = repo();
    fs::create_dir(r.root.join("data")).unwrap();
    fs::write(r.root.join("data/train.bin"), "v1").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Data"]);
    ok(&r.root, &["switch", "-c", "empty"]);
    fs::remove_dir_all(r.root.join("data")).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "No data"]);

    fs::write(r.root.join(".barosignore"), "data/\n").unwrap();
    fs::create_dir(r.root.join("data")).unwrap();
    fs::write(r.root.join("data/train.bin"), "mine").unwrap();
    assert!(fails(&r.root, &["switch", "main"]).contains("would be overwritten"));
    assert_eq!(
        fs::read_to_string(r.root.join("data/train.bin")).unwrap(),
        "mine"
    );

    fs::remove_dir_all(r.root.join("data")).unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), r.root.join("data")).unwrap();
    assert!(fails(&r.root, &["switch", "--force", "main"]).contains("symbolic link"));
    assert!(!outside.path().join("train.bin").exists());
}

#[test]
fn checkout_never_deletes_through_a_link() {
    let r = repo();
    fs::create_dir(r.root.join("data")).unwrap();
    fs::write(r.root.join("data/train.bin"), "v1").unwrap();
    fs::write(r.root.join("other.txt"), "main").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Data"]);
    ok(&r.root, &["switch", "-c", "without"]);
    fs::remove_dir_all(r.root.join("data")).unwrap();
    fs::write(r.root.join("other.txt"), "without").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "No data"]);
    ok(&r.root, &["switch", "main"]);

    let big = tempfile::tempdir().unwrap();
    fs::rename(r.root.join("data"), big.path().join("data")).unwrap();
    std::os::unix::fs::symlink(big.path().join("data"), r.root.join("data")).unwrap();
    let err = fails(&r.root, &["switch", "--force", "without"]);
    assert!(
        err.contains("put the directory it points to in its place"),
        "{err}"
    );
    assert_eq!(
        fs::read_to_string(big.path().join("data/train.bin")).unwrap(),
        "v1"
    );
    assert_eq!(
        fs::read_to_string(r.root.join("other.txt")).unwrap(),
        "main"
    );
    assert!(ok(&r.root, &["status"]).contains("On branch main"));
}

/// Bug hunt #6: with `ck/latest.pt -> step-1000.pt`, `add .` and `status` never mentioned the
/// link, and a clone was missing it.
#[test]
fn a_link_to_a_file_is_named_where_it_is_left_out() {
    let r = repo();
    fs::create_dir(r.root.join("ck")).unwrap();
    fs::write(r.root.join("ck/step-1000.pt"), "w\n").unwrap();
    std::os::unix::fs::symlink("step-1000.pt", r.root.join("ck/latest.pt")).unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), r.root.join("data")).unwrap();

    let added = said(&r.root, &["add", "."]);
    assert!(
        added.contains("left out the symbolic link ck/latest.pt"),
        "{added}"
    );
    let status = ok(&r.root, &["status"]);
    assert!(
        status.contains("Symbolic links, which baros does not track")
            && status.contains("ck/latest.pt"),
        "{status}"
    );
    assert!(!status.contains("data"), "{status}");
    assert_eq!(ok(&r.root, &["status", "-s"]), "A  ck/step-1000.pt\n");
}

#[test]
fn a_linked_dataset_directory_stays_usable() {
    let r = repo();
    fs::create_dir(r.root.join("data")).unwrap();
    fs::write(r.root.join("data/train.bin"), "v1").unwrap();
    fs::write(r.root.join("config.yaml"), "lr: 1\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Data"]);
    ok(&r.root, &["switch", "-c", "exp"]);
    fs::write(r.root.join("config.yaml"), "lr: 2\n").unwrap();
    ok(&r.root, &["add", "config.yaml"]);
    ok(&r.root, &["commit", "-m", "Rate"]);

    let big = tempfile::tempdir().unwrap();
    fs::rename(r.root.join("data"), big.path().join("data")).unwrap();
    std::os::unix::fs::symlink(big.path().join("data"), r.root.join("data")).unwrap();
    assert!(ok(&r.root, &["status"]).contains("working tree clean"));
    ok(&r.root, &["switch", "main"]);
    assert_eq!(
        fs::read_to_string(r.root.join("config.yaml")).unwrap(),
        "lr: 1\n"
    );
    ok(&r.root, &["switch", "exp"]);
    assert_eq!(
        fs::read_to_string(big.path().join("data/train.bin")).unwrap(),
        "v1"
    );
}

#[test]
fn force_discards_changes() {
    let r = repo();
    fs::write(r.root.join("config.yaml"), "lr: 1\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    fs::write(r.root.join("config.yaml"), "lr: 2\n").unwrap();
    assert!(fails(&r.root, &["checkout", "HEAD"]).contains("--force"));
    ok(&r.root, &["checkout", "--force", "main"]);
    assert_eq!(
        fs::read_to_string(r.root.join("config.yaml")).unwrap(),
        "lr: 1\n"
    );
    assert!(ok(&r.root, &["status"]).contains("working tree clean"));
}

#[test]
fn checkout_head_stays_on_the_branch() {
    let r = repo();
    fs::write(r.root.join("config.yaml"), "lr: 1\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    fs::write(r.root.join("config.yaml"), "lr: 2\n").unwrap();
    let err = said(&r.root, &["checkout", "--force", "HEAD"]);
    assert!(err.contains("main checked out again"), "{err}");
    assert_eq!(
        fs::read_to_string(r.root.join("config.yaml")).unwrap(),
        "lr: 1\n"
    );
    ok(&r.root, &["checkout", "HEAD"]);
    assert!(ok(&r.root, &["status"]).contains("On branch main"));

    fs::write(r.root.join("config.yaml"), "lr: 3\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Two"]);
    assert!(ok(&r.root, &["log", "-n", "1", "--oneline", "main"]).contains("Two"));

    ok(&r.root, &["checkout", "HEAD~1"]);
    ok(&r.root, &["checkout", "--force", "HEAD"]);
    assert!(ok(&r.root, &["status"]).contains("HEAD detached at"));
}

#[test]
fn a_path_can_turn_from_a_directory_into_a_file_and_back() {
    let r = repo();
    fs::create_dir(r.root.join("d")).unwrap();
    fs::write(r.root.join("d/x"), "1").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Directory"]);
    ok(&r.root, &["switch", "-c", "file"]);
    fs::remove_dir_all(r.root.join("d")).unwrap();
    fs::write(r.root.join("d"), "2").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "File"]);
    ok(&r.root, &["switch", "main"]);
    assert_eq!(fs::read_to_string(r.root.join("d/x")).unwrap(), "1");
    ok(&r.root, &["switch", "file"]);
    assert_eq!(fs::read_to_string(r.root.join("d")).unwrap(), "2");

    fs::create_dir(r.root.join("e")).unwrap();
    ok(&r.root, &["switch", "main"]);
    fs::write(r.root.join("e/y"), "3").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Inside e"]);
    ok(&r.root, &["switch", "file"]);
    fs::write(r.root.join("e"), "untracked").unwrap();
    let err = fails(&r.root, &["switch", "main"]);
    assert!(
        err.contains("e is not tracked and would be overwritten"),
        "{err}"
    );
    assert_eq!(fs::read_to_string(r.root.join("d")).unwrap(), "2");
    ok(&r.root, &["switch", "--force", "main"]);
    assert_eq!(fs::read_to_string(r.root.join("e/y")).unwrap(), "3");

    fs::write(r.root.join("d/z"), "mine").unwrap();
    let err = fails(&r.root, &["switch", "file"]);
    assert!(
        err.contains("d is a directory of files this version does not track"),
        "{err}"
    );
    assert!(err.contains("move it aside"), "{err}");
    assert_eq!(fs::read_to_string(r.root.join("d/x")).unwrap(), "1");
}

#[test]
fn a_merge_that_makes_a_path_both_file_and_directory_stops_first() {
    let r = repo();
    fs::write(r.root.join("p"), "1").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "File"]);
    ok(&r.root, &["branch", "other"]);
    fs::write(r.root.join("p"), "2").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Changed"]);
    ok(&r.root, &["switch", "other"]);
    fs::remove_file(r.root.join("p")).unwrap();
    fs::create_dir(r.root.join("p")).unwrap();
    fs::write(r.root.join("p/q"), "3").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Directory"]);
    ok(&r.root, &["switch", "main"]);
    let err = fails(&r.root, &["merge", "other", "--prefer", "ours"]);
    assert!(err.contains("a file and the other a directory"), "{err}");
    assert_eq!(fs::read_to_string(r.root.join("p")).unwrap(), "2");
    assert!(ok(&r.root, &["status"]).contains("working tree clean"));
}

#[test]
fn force_puts_back_a_path_that_changed_kind() {
    let r = repo();
    fs::write(r.root.join("p"), "1").unwrap();
    fs::create_dir(r.root.join("a")).unwrap();
    fs::write(r.root.join("a/b"), "2").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Both"]);
    fs::remove_file(r.root.join("p")).unwrap();
    fs::create_dir(r.root.join("p")).unwrap();
    fs::write(r.root.join("p/mine"), "keep").unwrap();
    let err = fails(&r.root, &["checkout", "--force", "HEAD"]);
    assert!(
        err.contains("p is a directory of files this version does not track"),
        "{err}"
    );
    assert!(r.root.join("p/mine").exists());
    fs::remove_dir_all(r.root.join("p")).unwrap();
    fs::remove_dir_all(r.root.join("a")).unwrap();
    fs::write(r.root.join("a"), "a file now").unwrap();
    ok(&r.root, &["checkout", "--force", "HEAD"]);
    assert_eq!(fs::read_to_string(r.root.join("p")).unwrap(), "1");
    assert_eq!(fs::read_to_string(r.root.join("a/b")).unwrap(), "2");
}

#[test]
fn an_ignored_file_that_already_matches_is_taken_over() {
    let r = repo();
    fs::create_dir(r.root.join("data")).unwrap();
    fs::write(r.root.join("data/train.bin"), "v1").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Data"]);
    ok(&r.root, &["switch", "-c", "empty"]);
    fs::remove_dir_all(r.root.join("data")).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "No data"]);
    fs::write(r.root.join(".barosignore"), "data/\n").unwrap();
    fs::create_dir(r.root.join("data")).unwrap();
    fs::write(r.root.join("data/train.bin"), "v1").unwrap();
    ok(&r.root, &["switch", "main"]);
    assert_eq!(
        fs::read_to_string(r.root.join("data/train.bin")).unwrap(),
        "v1"
    );
    assert!(
        ok(&r.root, &["status", "-s"])
            .lines()
            .all(|l| l.starts_with("??"))
    );
}
