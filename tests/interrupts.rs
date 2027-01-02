//! Ctrl-C during add, checkout and run: SIGINT to baros alone, or to its whole process group as
//! a terminal sends it. Whatever baros was doing, the next command finds a consistent repository.

mod common;

use std::fs::{self, File, OpenOptions, TryLockError};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::*;

/// Starts baros in a session of its own, so that its group takes SIGINT the way a terminal's
/// foreground group does. In a background group of the test's session, `sh` would ignore it.
fn start(dir: &Path, args: &[&str]) -> Child {
    let mut command = command(dir, args);
    // SAFETY: setsid is async-signal-safe and touches nothing the parent shares.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Ctrl-C at a terminal: SIGINT to every process in the foreground group.
fn ctrl_c(child: &Child) {
    // SAFETY: kill only sends a signal; the group is the child's own.
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGINT) }, 0);
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Whether another process holds the lock a baros command takes on `lock`.
fn is_held(lock: &Path) -> bool {
    let Ok(file) = OpenOptions::new().write(true).open(lock) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

fn hold(lock: &Path) -> File {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .unwrap();
    file.lock().unwrap();
    file
}

fn interrupted(out: &Output) -> bool {
    out.status.signal() == Some(libc::SIGINT)
}

/// Files a killed baros left half written in the working tree, outside `.baros`.
fn leftovers(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            if name == ".baros" {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                pending.push(entry.path());
            } else if name.starts_with(".baros-tmp-") {
                found.push(name);
            }
        }
    }
    found
}

#[test]
fn ctrl_c_during_add_leaves_the_index_as_it_was() {
    let r = repo();
    fs::write(r.root.join("a.txt"), "a\n").unwrap();
    ok(&r.root, &["add", "a.txt"]);
    ok(&r.root, &["commit", "-m", "First"]);
    File::create(r.root.join("big.bin"))
        .unwrap()
        .set_len(8 << 30)
        .unwrap();

    let add = start(&r.root, &["add", "big.bin"]);
    wait_until("add holds the working tree", || {
        is_held(&r.root.join(".baros/worktree.lock"))
    });
    thread::sleep(Duration::from_millis(300));
    ctrl_c(&add);
    let out = add.wait_with_output().unwrap();
    assert!(interrupted(&out), "{:?}", out.status);

    assert_eq!(ok(&r.root, &["status", "-s"]), "?? big.bin\n");
    assert!(leftovers(&r.root).is_empty());
    fs::write(r.root.join("a.txt"), "a2\n").unwrap();
    ok(&r.root, &["add", "a.txt"]);
    ok(&r.root, &["commit", "-m", "After the interrupted add"]);
    assert_eq!(ok(&r.root, &["status", "-s"]), "?? big.bin\n");
}

#[test]
fn ctrl_c_ends_a_wait_for_the_working_tree() {
    let r = repo();
    fs::write(r.root.join("a.txt"), "a\n").unwrap();
    let held = hold(&r.root.join(".baros/worktree.lock"));
    let add = start(&r.root, &["add", "a.txt"]);
    thread::sleep(Duration::from_millis(1500));
    ctrl_c(&add);
    let out = add.wait_with_output().unwrap();
    assert!(interrupted(&out), "{:?}", out.status);
    drop(held);
    assert_eq!(ok(&r.root, &["status", "-s"]), "?? a.txt\n");
    ok(&r.root, &["add", "a.txt"]);
}

#[test]
fn ctrl_c_during_checkout_and_checking_out_again_finishes_it() {
    let r = repo();
    let weights: Vec<(String, Vec<u8>)> = (0..24)
        .map(|i| (format!("w{i:02}.bin"), noise(1 << 20, i + 1)))
        .collect();
    for (name, bytes) in &weights {
        fs::write(r.root.join(name), bytes).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Weights"]);
    ok(&r.root, &["switch", "-c", "empty"]);
    for (name, _) in &weights {
        fs::remove_file(r.root.join(name)).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "No weights"]);

    let checkout = start(&r.root, &["checkout", "main"]);
    wait_until("checkout holds the working tree", || {
        is_held(&r.root.join(".baros/worktree.lock"))
    });
    thread::sleep(Duration::from_millis(20));
    ctrl_c(&checkout);
    let out = checkout.wait_with_output().unwrap();
    assert!(
        interrupted(&out) || out.status.success(),
        "{:?}",
        out.status
    );

    let status = ok(&r.root, &["status"]);
    assert!(
        status.contains("On branch empty") || status.contains("On branch main"),
        "{status}"
    );
    ok(&r.root, &["checkout", "main"]);
    for (name, bytes) in &weights {
        assert_eq!(&fs::read(r.root.join(name)).unwrap(), bytes, "{name}");
    }
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
}

#[test]
fn ctrl_c_during_a_run_records_it_as_interrupted_with_its_outputs() {
    let r = repo();
    fs::write(
        r.root.join("train.sh"),
        "mkdir -p ck && echo w > ck/model.pt && baros metric loss 0.5 && touch started && sleep 30\n",
    )
    .unwrap();
    ok(&r.root, &["add", "train.sh"]);
    ok(&r.root, &["commit", "-m", "Train"]);

    let run = start(&r.root, &["run", "-o", "ck", "--", "sh", "train.sh"]);
    wait_until("the script has started", || r.root.join("started").exists());
    let asked = Instant::now();
    ctrl_c(&run);
    let out = run.wait_with_output().unwrap();
    assert!(asked.elapsed() < Duration::from_secs(10));
    assert_eq!(out.status.code(), Some(130), "{:?}", out.status);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("signal 2"), "{err}");

    let runs = ok(&r.root, &["runs"]);
    assert!(
        runs.contains("signal 2") && runs.contains("loss 0.5"),
        "{runs}"
    );
    let id = runs.split_whitespace().next().unwrap();
    assert_eq!(fs::read_dir(r.root.join(".baros/runs")).unwrap().count(), 0);
    fs::remove_dir_all(r.root.join("ck")).unwrap();
    ok(&r.root, &["checkout", id]);
    assert_eq!(
        fs::read_to_string(r.root.join("ck/model.pt")).unwrap(),
        "w\n"
    );
}

#[test]
fn ctrl_c_before_a_run_starts_its_command_records_nothing() {
    let r = repo();
    fs::write(r.root.join("train.sh"), "touch ran\n").unwrap();
    ok(&r.root, &["add", "train.sh"]);
    ok(&r.root, &["commit", "-m", "Train"]);

    let held = hold(&r.root.join(".baros/worktree.lock"));
    let run = start(&r.root, &["run", "--", "sh", "train.sh"]);
    thread::sleep(Duration::from_millis(1500));
    ctrl_c(&run);
    let out = run.wait_with_output().unwrap();
    drop(held);
    assert!(interrupted(&out), "{:?}", out.status);
    assert!(!r.root.join("ran").exists());
    assert_eq!(ok(&r.root, &["runs"]), "");
    assert_eq!(fs::read_dir(r.root.join(".baros/runs")).unwrap().count(), 0);
}
