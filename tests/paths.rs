//! File names people actually have: other scripts, combining marks, spaces, leading dashes,
//! names at the length limits, and names no checkout can write everywhere.

mod common;

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

use common::*;

/// Every file below `dir`, outside `.baros`, with its bytes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(at) = pending.pop() {
        for entry in fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().unwrap() == ".baros" {
                continue;
            }
            if path.is_dir() {
                pending.push(path);
            } else {
                let rel = path.strip_prefix(dir).unwrap().to_str().unwrap().to_owned();
                out.insert(rel, fs::read(&path).unwrap());
            }
        }
    }
    out
}

#[test]
fn names_in_any_script_check_out_as_they_were_added() {
    let r = repo();
    let names = [
        "\u{1f680} launch.bin",
        "\u{1f469}\u{200d}\u{1f469}\u{200d}\u{1f467}.txt",
        "\u{5e9}\u{5dc}\u{5d5}\u{5dd}.txt",
        "\u{645}\u{631}\u{62d}\u{628}\u{627}.csv",
        "\u{6a1f}\u{578b}/\u{91cd}\u{307f}.bin",
        "e\u{301}\u{302}\u{303}.txt",
        "-dash.txt",
        "--force",
        "runs/ leading space.txt",
        "runs/trailing space.txt ",
        "two  spaces/and  more.txt",
        &"n".repeat(255),
        &format!("{}x", "\u{e9}".repeat(127)),
    ];
    for (i, name) in names.iter().enumerate() {
        let path = r.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("{i}: {name}\n")).unwrap();
    }
    let before = files(&r.root);
    assert_eq!(before.len(), names.len());
    assert!(said(&r.root, &["add", "."]).contains(&format!("staged {} files", names.len())));
    ok(&r.root, &["commit", "-m", "Odd names"]);
    assert_eq!(ok(&r.root, &["status", "-s"]), "");

    ok(&r.root, &["switch", "-c", "empty"]);
    for name in &names {
        fs::remove_file(r.root.join(name)).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Nothing"]);
    ok(&r.root, &["switch", "main"]);
    assert_eq!(files(&r.root), before);
    assert_eq!(ok(&r.root, &["status", "-s"]), "");

    fs::write(r.root.join("--force"), "changed\n").unwrap();
    fs::write(r.root.join("-dash.txt"), "changed\n").unwrap();
    ok(&r.root, &["add", "--", "--force"]);
    ok(&r.root, &["add", "./-dash.txt"]);
    assert_eq!(ok(&r.root, &["status", "-s"]), "M  --force\nM  -dash.txt\n");
    ok(&r.root, &["commit", "-m", "Dashes"]);
    let log = ok(&r.root, &["log", "--oneline", "--", "--force"]);
    assert_eq!(log.lines().count(), 2, "{log}");
}

#[test]
fn a_name_typed_in_another_case_or_normalization_is_added_as_listed() {
    let r = repo();
    let nfd = "cafe\u{301}.txt";
    let nfc = "caf\u{e9}.txt";
    fs::write(r.root.join(nfd), "nfd\n").unwrap();
    fs::create_dir(r.root.join("Data")).unwrap();
    fs::write(r.root.join("Data/Train.csv"), "x\n").unwrap();

    for (typed, listed) in [(nfc, nfd), ("data/train.CSV", "Data/Train.csv")] {
        if fs::symlink_metadata(r.root.join(typed)).is_ok() {
            ok(&r.root, &["add", typed]);
            let status = ok(&r.root, &["status", "-s"]);
            assert!(status.contains(&format!("A  {listed}\n")), "{status}");
            assert!(!status.contains(typed), "{status}");
        } else {
            let err = fails(&r.root, &["add", typed]);
            assert!(err.contains("did not match any files"), "{err}");
        }
    }
}

#[test]
fn a_name_no_checkout_can_write_everywhere_is_refused_with_the_reason() {
    let long = "\u{e9}".repeat(200);
    let cases = [
        ("new\nline.txt", "new*", "control character"),
        ("tab\there.txt", "tab*", "control character"),
        ("esc\u{1b}[31mred.txt", "esc*", "control character"),
        (&long, "\u{e9}*", "longer than 255 bytes"),
    ];
    for (name, pattern, reason) in cases {
        let r = repo();
        fs::write(r.root.join("ok.txt"), "ok\n").unwrap();
        if fs::write(r.root.join(name), "x\n").is_err() {
            continue;
        }
        let err = fails(&r.root, &["add", "."]);
        assert!(err.contains(reason), "{name:?}: {err}");
        assert!(
            err.contains("rename it, or list it in .barosignore"),
            "{name:?}: {err}"
        );
        assert!(!err.contains('\u{1b}'), "{name:?}: {err}");
        assert!(!ok(&r.root, &["status", "-s"]).contains("A  "));

        let status = ok(&r.root, &["status"]);
        assert!(!status.contains('\u{1b}') && !status.contains("new\nline"));

        fs::write(r.root.join(".barosignore"), format!("{pattern}\n")).unwrap();
        assert!(said(&r.root, &["add", "."]).contains("staged 2 files"));
    }
}

/// Makes `levels` directories of 250-byte names inside one another below `root`, with a file at
/// the bottom, through directory descriptors, since the whole path is longer than any call that
/// takes one accepts.
fn deep_file(root: &Path, levels: usize) {
    let open = |at: i32, name: &CString, flags: i32| -> OwnedFd {
        // SAFETY: `name` is a valid C string, and a non-negative result is a descriptor nothing
        // else owns.
        unsafe {
            let fd = libc::openat(at, name.as_ptr(), flags, 0o644);
            assert!(fd >= 0, "{}", std::io::Error::last_os_error());
            OwnedFd::from_raw_fd(fd)
        }
    };
    let mut dir: OwnedFd = fs::File::open(root).unwrap().into();
    for level in 0..levels {
        let name = CString::new(vec![b'a' + level as u8; 250]).unwrap();
        // SAFETY: as above; mkdirat only reads the name.
        assert_eq!(
            unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o755) },
            0
        );
        dir = open(dir.as_raw_fd(), &name, libc::O_RDONLY | libc::O_DIRECTORY);
    }
    let file = CString::new("w.txt").unwrap();
    open(dir.as_raw_fd(), &file, libc::O_WRONLY | libc::O_CREAT);
}

#[test]
fn a_path_longer_than_the_system_takes_stops_add_and_status_cleanly() {
    let r = repo();
    fs::write(r.root.join("ok.txt"), "ok\n").unwrap();
    deep_file(&r.root, 17);
    for args in [&["status"][..], &["add", "."]] {
        let err = fails(&r.root, args);
        assert!(err.contains("File name too long"), "{args:?}: {err}");
    }
    fs::write(r.root.join(".barosignore"), "aaaa*/\n").unwrap();
    ok(&r.root, &["add", "."]);
    assert_eq!(
        ok(&r.root, &["status", "-s"]),
        "A  .barosignore\nA  ok.txt\n"
    );
}
