mod common;

use std::fs;
use std::os::unix::fs::symlink;

use common::*;

/// Someone else's `.baros` above a directory that is not a repository yet, as another user of a
/// shared volume could plant one. A test cannot make a file for another user, so the marker is
/// a link to a file root owns.
#[test]
fn a_repository_another_user_owns_is_refused() {
    // SAFETY: geteuid has no preconditions and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    let project = shared.join("victim/proj");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("model.pt"), "private weights\n").unwrap();
    symlink("/etc/hosts", shared.join(".baros")).unwrap();

    for args in [&["add", "model.pt"][..], &["status"]] {
        let refused = fails(&project, args);
        assert!(refused.contains("belongs to another user"), "{refused}");
        assert!(refused.contains("BAROS_SAFE_DIRECTORIES"), "{refused}");
    }

    let root = fs::canonicalize(&shared).unwrap();
    let trusted = command(&project, &["status"])
        .env("BAROS_SAFE_DIRECTORIES", &root)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&trusted.stderr);
    assert!(said.contains("moved or deleted"), "{said}");
}
