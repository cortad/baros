//! What files hold, kept byte for byte: CRLF and lone CR line endings, no final newline, empty
//! files, and the directories that hold no files at all.

mod common;

use std::fs;
use std::path::Path;

use common::*;

const ODD: [(&str, &[u8]); 7] = [
    ("crlf.txt", b"one\r\ntwo\r\n"),
    ("cr.txt", b"one\rtwo\r"),
    ("mixed.txt", b"one\r\ntwo\nthree"),
    ("no-newline.txt", b"no newline at the end"),
    ("only-crlf.txt", b"\r\n"),
    ("nul.bin", b"a\0b\0\r\n"),
    ("empty.txt", b""),
];

fn read(root: &Path, name: &str) -> Vec<u8> {
    fs::read(root.join(name)).unwrap()
}

#[test]
fn line_endings_and_missing_newlines_check_out_byte_for_byte() {
    let r = repo();
    for (name, bytes) in ODD {
        fs::write(r.root.join(name), bytes).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Odd endings"]);
    assert_eq!(ok(&r.root, &["status", "-s"]), "");

    for (name, _) in ODD {
        fs::write(r.root.join(name), "replaced\n").unwrap();
    }
    ok(&r.root, &["checkout", "--force", "main"]);
    for (name, bytes) in ODD {
        assert_eq!(read(&r.root, name), bytes, "{name}");
    }
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
}

#[test]
fn a_change_of_line_ending_or_final_newline_alone_is_a_change() {
    let r = repo();
    fs::write(r.root.join("lf.txt"), "one\ntwo\n").unwrap();
    fs::write(r.root.join("eol.txt"), "last line\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "LF"]);

    fs::write(r.root.join("lf.txt"), "one\r\ntwo\r\n").unwrap();
    fs::write(r.root.join("eol.txt"), "last line").unwrap();
    assert_eq!(ok(&r.root, &["status", "-s"]), " M eol.txt\n M lf.txt\n");
    let diff = ok(&r.root, &["diff"])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(diff.contains("M eol.txt 10 B -> 9 B"), "{diff}");
    assert!(diff.contains("M lf.txt 8 B -> 10 B"), "{diff}");
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "CRLF"]);
    ok(&r.root, &["checkout", "HEAD~1"]);
    assert_eq!(read(&r.root, "lf.txt"), b"one\ntwo\n");
    assert_eq!(read(&r.root, "eol.txt"), b"last line\n");
}

/// main and side, each with its own edits to a base of CRLF, no-newline and empty files.
fn diverged(main_edits: &[(&str, &[u8])], side_edits: &[(&str, &[u8])]) -> Repo {
    let r = repo();
    for (name, bytes) in ODD {
        fs::write(r.root.join(name), bytes).unwrap();
    }
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Base"]);
    ok(&r.root, &["branch", "side"]);
    for (branch, edits) in [("main", main_edits), ("side", side_edits)] {
        ok(&r.root, &["switch", branch]);
        for (name, bytes) in edits {
            fs::write(r.root.join(name), bytes).unwrap();
        }
        ok(&r.root, &["add", "."]);
        ok(&r.root, &["commit", "-m", &format!("Edit on {branch}")]);
    }
    ok(&r.root, &["switch", "main"]);
    r
}

#[test]
fn a_merge_keeps_the_bytes_of_the_side_that_changed_each_file() {
    let r = diverged(
        &[("crlf.txt", b"one\r\nTWO\r\n"), ("empty.txt", b"filled")],
        &[("no-newline.txt", b"still none"), ("cr.txt", b"")],
    );
    ok(&r.root, &["merge", "side"]);
    assert_eq!(read(&r.root, "crlf.txt"), b"one\r\nTWO\r\n");
    assert_eq!(read(&r.root, "empty.txt"), b"filled");
    assert_eq!(read(&r.root, "no-newline.txt"), b"still none");
    assert_eq!(read(&r.root, "cr.txt"), b"");
    assert_eq!(read(&r.root, "mixed.txt"), b"one\r\ntwo\nthree");
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
}

#[test]
fn a_merge_of_two_edits_to_one_file_keeps_either_side_exactly() {
    let main: &[u8] = b"main\r\nedit\r\n";
    let side: &[u8] = b"side edit, no newline";
    let r = diverged(&[("crlf.txt", main)], &[("crlf.txt", side)]);
    let err = fails(&r.root, &["merge", "side"]);
    assert!(
        err.contains("--prefer") && err.contains("crlf.txt"),
        "{err}"
    );
    assert_eq!(read(&r.root, "crlf.txt"), main);
    assert_eq!(ok(&r.root, &["status", "-s"]), "");

    ok(&r.root, &["merge", "side", "--prefer", "theirs"]);
    assert_eq!(read(&r.root, "crlf.txt"), side);
    ok(&r.root, &["checkout", "HEAD~1"]);
    assert_eq!(read(&r.root, "crlf.txt"), main);
}

#[test]
fn add_says_why_a_directory_without_files_or_a_pipe_is_left_out() {
    let r = repo();
    fs::write(r.root.join("ok.txt"), "ok\n").unwrap();
    fs::create_dir(r.root.join("empty")).unwrap();
    fs::create_dir_all(r.root.join("nested/only/dirs")).unwrap();
    let pipe = std::ffi::CString::new(r.root.join("pipe").to_str().unwrap()).unwrap();
    // SAFETY: `pipe` is a valid C string that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o644) }, 0);

    assert_eq!(ok(&r.root, &["status", "-s"]), "?? ok.txt\n");
    for dir in ["empty", "nested", "nested/only"] {
        let err = fails(&r.root, &["add", dir]);
        assert!(
            err.contains(&format!("{dir} holds no files")),
            "{dir}: {err}"
        );
    }
    let err = fails(&r.root, &["add", "pipe"]);
    assert!(err.contains("pipe is not a regular file"), "{err}");
    assert!(said(&r.root, &["add", "."]).contains("staged 1 file"));
}

#[test]
fn checkout_removes_the_directories_it_empties_and_no_others() {
    let r = repo();
    fs::create_dir_all(r.root.join("data/deep")).unwrap();
    fs::write(r.root.join("data/deep/x"), "x").unwrap();
    fs::write(r.root.join("keep.txt"), "k").unwrap();
    fs::create_dir(r.root.join("mine")).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Data"]);
    ok(&r.root, &["switch", "-c", "no-data"]);
    fs::remove_dir_all(r.root.join("data")).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "No data"]);

    ok(&r.root, &["switch", "main"]);
    fs::create_dir(r.root.join("data/also-mine")).unwrap();
    ok(&r.root, &["switch", "no-data"]);
    assert!(!r.root.join("data/deep").exists());
    assert!(r.root.join("data/also-mine").is_dir());
    assert!(r.root.join("mine").is_dir());
    assert_eq!(ok(&r.root, &["status", "-s"]), "");
}
