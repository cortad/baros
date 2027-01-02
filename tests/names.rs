//! Paths that differ only in case or Unicode normalization, which macOS takes for one file.

mod common;

use std::fs;
use std::path::Path;

use common::*;

const RENAMES: [(&str, &str); 3] = [
    ("Model.bin", "model.bin"),
    ("caf\u{e9}.bin", "cafe\u{301}.bin"),
    ("Data/x.bin", "data/x.bin"),
];

/// Whether `path` is on disk under exactly that name, as a directory lists it.
fn listed(root: &Path, path: &str) -> bool {
    let mut dir = root.to_path_buf();
    path.split('/').all(|part| {
        let found = fs::read_dir(&dir)
            .unwrap()
            .any(|e| e.unwrap().file_name() == part);
        dir.push(part);
        found
    })
}

fn rename(root: &Path, old: &str, new: &str) {
    let top = |path: &str| root.join(path.split('/').next().unwrap());
    fs::rename(top(old), top(new)).unwrap();
}

#[test]
fn a_rename_in_case_or_normalization_is_a_rename() {
    for (old, new) in RENAMES {
        for whole_tree in [true, false] {
            let r = repo();
            let path = r.root.join(old);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "v1\n").unwrap();
            ok(&r.root, &["add", "."]);
            ok(&r.root, &["commit", "-m", "One"]);
            rename(&r.root, old, new);
            fs::write(r.root.join(new), "v2\n").unwrap();
            let status = ok(&r.root, &["status", "-s"]);
            assert!(status.contains(&format!(" D {old}\n")), "{old:?}: {status}");
            ok(&r.root, &["add", if whole_tree { "." } else { new }]);
            let staged = ok(&r.root, &["status", "-s"]);
            let mut lines: Vec<&str> = staged.lines().map(|l| &l[..3]).collect();
            lines.sort();
            assert!(
                staged.contains(&format!("D  {old}\n")) && lines == ["A  ", "D  "],
                "{old:?}: {staged}"
            );
            ok(&r.root, &["commit", "-m", "Two"]);

            ok(&r.root, &["checkout", "HEAD~1"]);
            assert!(listed(&r.root, old) && !listed(&r.root, new), "{old:?}");
            assert_eq!(fs::read_to_string(r.root.join(old)).unwrap(), "v1\n");
            assert_eq!(ok(&r.root, &["status", "-s"]), "", "{old:?}");
            ok(&r.root, &["checkout", "main"]);
            assert!(listed(&r.root, new) && !listed(&r.root, old), "{old:?}");
            assert_eq!(fs::read_to_string(r.root.join(new)).unwrap(), "v2\n");
            assert_eq!(ok(&r.root, &["status", "-s"]), "", "{old:?}");
        }
    }
}

#[test]
fn a_remote_tree_with_two_spellings_of_one_path_is_refused() {
    for (a, b) in [
        ("Config.yaml", "config.yaml"),
        ("caf\u{e9}.txt", "cafe\u{301}.txt"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("shared");
        let victim = dir.path().join("victim");
        fs::create_dir(&victim).unwrap();
        ok(&victim, &["init"]);
        let store = |bytes: &[u8]| {
            let id = blake3::hash(bytes).to_hex().to_string();
            let path = shared.join("objects").join(&id[..2]).join(&id[2..]);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
            id
        };
        let mut entries = [(a, store(b"reviewed\n")), (b, store(b"swapped!\n"))];
        entries.sort();
        let lines: String = entries
            .iter()
            .map(|(name, id)| format!("- blob {id} 9 {name}\n"))
            .collect();
        let tree = store(format!("tree\n{lines}").as_bytes());
        let commit =
            store(format!("commit\ntree {tree}\nauthor Eve <eve@example.com> 0\n\nx\n").as_bytes());
        fs::create_dir_all(shared.join("refs/heads")).unwrap();
        fs::write(shared.join("refs/heads/main"), format!("{commit}\n")).unwrap();
        fs::write(shared.join("baros"), "baros remote 1\n").unwrap();
        let shared = shared.display().to_string();
        ok(&victim, &["remote", "add", "origin", &shared]);
        let err = fails(&victim, &["pull"]);
        assert!(
            err.contains("are one path on disks that ignore case"),
            "{err}"
        );
        assert_eq!(fs::read_dir(&victim).unwrap().count(), 1, "{a:?}");
        let err = fails(dir.path(), &["clone", &shared, "copy"]);
        assert!(
            err.contains("are one path on disks that ignore case"),
            "{err}"
        );
    }
}

#[test]
fn two_spellings_of_one_path_are_not_added() {
    let r = repo();
    fs::write(r.root.join("Config.yaml"), "a\n").unwrap();
    fs::write(r.root.join("config.yaml"), "b\n").unwrap();
    if fs::read_dir(&r.root).unwrap().count() < 3 {
        return; // one file on this disk: nothing to refuse
    }
    let err = fails(&r.root, &["add", "."]);
    assert!(
        err.contains("\"Config.yaml\" and \"config.yaml\" are one path")
            && err.contains("rename one of them"),
        "{err}"
    );
    assert_eq!(ok(&r.root, &["status", "-s"]).lines().count(), 2);
}
