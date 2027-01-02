mod common;

use std::fs;
use std::path::Path;

use common::*;

fn leftovers(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".baros-tmp-"))
        .collect()
}

/// Kills a checkout of `ck/w.bin` once its temporary file is there, as
/// `baros checkout --force HEAD~1 & sleep 0.1; kill -9 $!` does, trying both ways until a kill
/// lands before the rename.
fn kill_mid_checkout(root: &Path) {
    for attempt in 0..40 {
        let rev = if attempt % 2 == 0 { "HEAD~1" } else { "main" };
        let mut child = command(root, &["checkout", "--force", rev])
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        while child.try_wait().unwrap().is_none() {
            if !leftovers(&root.join("ck")).is_empty() {
                child.kill().unwrap();
                break;
            }
        }
        child.wait().unwrap();
        if !leftovers(&root.join("ck")).is_empty() {
            return;
        }
    }
    panic!("no checkout was caught before its rename");
}

#[test]
fn a_killed_checkout_leaves_nothing_behind_for_good() {
    let r = repo();
    fs::create_dir(r.root.join("ck")).unwrap();
    for seed in [1, 2] {
        fs::write(r.root.join("ck/w.bin"), noise(24 << 20, seed)).unwrap();
        ok(&r.root, &["add", "."]);
        ok(&r.root, &["commit", "-m", &format!("v{seed}")]);
    }
    kill_mid_checkout(&r.root);
    fs::write(r.root.join("ck/.baros-tmp-notes"), "mine\n").unwrap();

    let status = ok(&r.root, &["status"]);
    assert!(
        status.contains("1 unfinished file") && status.contains("left by an interrupted checkout"),
        "{status}"
    );
    ok(&r.root, &["switch", "--force", "main"]);
    assert_eq!(leftovers(&r.root.join("ck")), [".baros-tmp-notes"]);
    assert!(!ok(&r.root, &["status"]).contains("unfinished"));
    assert_eq!(
        fs::read(r.root.join("ck/w.bin")).unwrap(),
        noise(24 << 20, 2)
    );
}

#[test]
fn what_a_killed_checkout_left_does_not_keep_a_working_tree() {
    let r = repo();
    fs::write(r.root.join("a.txt"), "a\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "One"]);
    ok(&r.root, &["worktree", "add", "../wide", "-b", "wide"]);
    let wide = r.root.parent().unwrap().join("wide");
    fs::write(wide.join(".baros-tmp-4242-0"), vec![0; 4096]).unwrap();
    ok(&r.root, &["worktree", "remove", "../wide"]);
    assert!(!wide.exists());
}
