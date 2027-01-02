//! Checkouts that stop partway, as on a full disk.

mod common;

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

use common::*;

#[test]
fn a_checkout_that_stops_partway_stages_nothing() {
    let r = repo();
    fs::create_dir(r.root.join("sub")).unwrap();
    for (path, text) in [("a.txt", "one\n"), ("sub/b.txt", "one\n")] {
        fs::write(r.root.join(path), text).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    for (path, text) in [
        ("a.txt", "two\n"),
        ("sub/b.txt", "two\n"),
        ("c.txt", "new\n"),
    ] {
        fs::write(r.root.join(path), text).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Two"]);

    let sub = r.root.join("sub");
    fs::set_permissions(&sub, Permissions::from_mode(0o555)).unwrap();
    let err = fails(&r.root, &["checkout", "HEAD~1"]);
    fs::set_permissions(&sub, Permissions::from_mode(0o755)).unwrap();
    assert!(err.contains("the checkout stopped partway"), "{err}");
    assert_eq!(fs::read_to_string(r.root.join("a.txt")).unwrap(), "one\n");

    assert_eq!(
        ok(&r.root, &["status", "-s"]),
        " M a.txt\n D c.txt\n",
        "what the checkout wrote is not staged"
    );
    assert!(fails(&r.root, &["commit", "-m", "oops"]).contains("nothing to commit"));
    ok(&r.root, &["checkout", "--force", "HEAD~1"]);
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
    assert_eq!(
        fs::read_to_string(r.root.join("sub/b.txt")).unwrap(),
        "one\n"
    );
}
