mod common;

use std::fs;

use common::*;

/// Bug hunt #12: after a real merge, `log` listed none of the merged branch's commits and
/// `log -- f2` showed only the merge commit.
#[test]
fn log_follows_every_parent_of_a_merge() {
    let r = repo();
    fs::write(r.root.join("f1"), "1\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Add f1"]);
    ok(&r.root, &["switch", "-c", "side"]);
    fs::write(r.root.join("f2"), "2\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Add f2 on side"]);
    ok(&r.root, &["switch", "main"]);
    fs::write(r.root.join("f3"), "3\n").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Add f3 on main"]);
    ok(&r.root, &["merge", "side"]);

    let subjects = |args: &[&str]| -> Vec<String> {
        ok(&r.root, args)
            .lines()
            .map(|l| l.split_once(' ').unwrap().1.to_owned())
            .map(|l| l.rsplit(") ").next().unwrap().to_owned())
            .collect()
    };
    let all = subjects(&["log", "--oneline"]);
    assert_eq!(all.len(), 4, "{all:?}");
    assert!(all[0].starts_with("Merge side"), "{all:?}");
    assert!(all.contains(&"Add f2 on side".to_owned()), "{all:?}");
    assert_eq!(all[3], "Add f1", "{all:?}");

    assert_eq!(
        subjects(&["log", "--oneline", "--", "f2"]),
        ["Add f2 on side"]
    );
    let mainline = subjects(&["log", "--oneline", "--first-parent"]);
    assert_eq!(mainline.len(), 3, "{mainline:?}");
    assert!(!mainline.contains(&"Add f2 on side".to_owned()));
    let merged = subjects(&["log", "--oneline", "--first-parent", "--", "f2"]);
    assert_eq!(merged.len(), 1);
    assert!(merged[0].starts_with("Merge side"), "{merged:?}");
}
