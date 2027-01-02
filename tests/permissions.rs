//! Files and directories baros cannot read, read-only files, and executable bits. Root reads
//! everything, so the tests that take access away say so and pass when run as root.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use common::*;

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    if root {
        eprintln!("skipped: root reads files whatever their mode");
    }
    root
}

#[test]
fn an_unreadable_file_stops_add_and_stages_nothing() {
    if is_root() {
        return;
    }
    let r = repo();
    fs::write(r.root.join("ok.txt"), "ok\n").unwrap();
    fs::write(r.root.join("secret.txt"), "s\n").unwrap();
    chmod(&r.root.join("secret.txt"), 0o000);
    let err = fails(&r.root, &["add", "."]);
    assert!(err.contains("cannot read secret.txt"), "{err}");
    assert!(err.contains("Permission denied"), "{err}");
    assert_eq!(ok(&r.root, &["status", "-s"]), "?? ok.txt\n?? secret.txt\n");
    chmod(&r.root.join("secret.txt"), 0o644);
    assert!(said(&r.root, &["add", "."]).contains("staged 2 files"));
}

#[test]
fn an_unreadable_directory_is_named_once_with_a_way_on() {
    if is_root() {
        return;
    }
    let r = repo();
    fs::write(r.root.join("ok.txt"), "ok\n").unwrap();
    fs::create_dir(r.root.join("locked")).unwrap();
    fs::write(r.root.join("locked/x"), "x\n").unwrap();
    chmod(&r.root.join("locked"), 0o000);
    for args in [&["status"][..], &["add", "."]] {
        let err = fails(&r.root, args);
        assert!(
            err.starts_with("error: cannot read locked: Permission denied"),
            "{args:?}: {err}"
        );
        assert!(err.contains("list it in .barosignore"), "{args:?}: {err}");
        assert!(
            !err.contains(&r.root.display().to_string()),
            "{args:?}: {err}"
        );
    }
    fs::write(r.root.join(".barosignore"), "locked/\n").unwrap();
    assert!(said(&r.root, &["add", "."]).contains("staged 2 files"));
    chmod(&r.root.join("locked"), 0o755);
}

#[test]
fn a_tracked_directory_that_turns_unreadable_is_never_taken_as_deleted() {
    if is_root() {
        return;
    }
    let r = repo();
    fs::create_dir(r.root.join("data")).unwrap();
    fs::write(r.root.join("data/train.bin"), "v1\n").unwrap();
    fs::write(r.root.join("ok.txt"), "ok\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Data"]);
    for locked in [0o000, 0o300] {
        chmod(&r.root.join("data"), locked);
        fails(&r.root, &["status"]);
        fails(&r.root, &["add", "."]);
        fails(&r.root, &["commit", "-m", "Lost data"]);
        chmod(&r.root.join("data"), 0o755);
        assert_eq!(ok(&r.root, &["status", "-s"]), "", "{locked:o}");
    }
}

#[test]
fn the_executable_bit_is_recorded_and_restored() {
    let r = repo();
    let script = r.root.join("train.sh");
    fs::write(&script, "#!/bin/sh\necho ok\n").unwrap();
    chmod(&script, 0o755);
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Executable"]);

    chmod(&script, 0o644);
    assert_eq!(ok(&r.root, &["status", "-s"]), " M train.sh\n");
    ok(&r.root, &["checkout", "--force", "main"]);
    assert_eq!(mode(&script) & 0o111, 0o111);

    ok(&r.root, &["switch", "-c", "plain"]);
    chmod(&script, 0o644);
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Not executable"]);
    ok(&r.root, &["switch", "main"]);
    assert_eq!(mode(&script) & 0o111, 0o111);
    ok(&r.root, &["switch", "plain"]);
    assert_eq!(mode(&script) & 0o111, 0);
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
}

#[test]
fn checkout_replaces_a_read_only_file() {
    let r = repo();
    let config = r.root.join("config.yaml");
    fs::write(&config, "lr: 1\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    ok(&r.root, &["switch", "-c", "two"]);
    fs::write(&config, "lr: 2\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Two"]);

    chmod(&config, 0o444);
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
    ok(&r.root, &["switch", "main"]);
    assert_eq!(fs::read_to_string(&config).unwrap(), "lr: 1\n");
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
}
