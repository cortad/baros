//! `baros checkout <rev> -- <path>`: some files of a version, a run's outputs or the files a run
//! ran on, while HEAD and the rest of the working tree stay.

mod common;

use std::fs;
use std::path::Path;

use common::*;

fn newest_run(dir: &Path) -> String {
    ok(dir, &["runs"])
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

fn read(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap()
}

/// A repository whose main has two commits: `One` writes v1 into train.py and model/, `Two`
/// writes v2 and adds model/extra.txt.
fn two_versions() -> Repo {
    let r = repo();
    fs::create_dir(r.root.join("model")).unwrap();
    for (version, message) in [("v1", "One"), ("v2", "Two")] {
        fs::write(r.root.join("train.py"), version).unwrap();
        fs::write(r.root.join("model/config.json"), version).unwrap();
        fs::write(r.root.join("model/weights.bin"), version).unwrap();
        if version == "v2" {
            fs::write(r.root.join("model/extra.txt"), "new").unwrap();
        }
        ok(&r.root, &["add", "."]);
        ok(&r.root, &["commit", "-m", message]);
    }
    r
}

#[test]
fn a_directory_comes_back_while_head_and_other_files_stay() {
    let r = two_versions();
    fs::write(r.root.join("train.py"), "mine").unwrap();
    let said = said(&r.root, &["checkout", "HEAD~1", "--", "model"]);
    assert_eq!(said, "checked out 2 files (4 B) from HEAD~1\n");
    assert_eq!(read(&r.root, "model/config.json"), "v1");
    assert_eq!(read(&r.root, "model/weights.bin"), "v1");
    assert_eq!(read(&r.root, "model/extra.txt"), "new");
    assert_eq!(read(&r.root, "train.py"), "mine");
    assert_eq!(
        ok(&r.root, &["status", "-s"]),
        "M  model/config.json\nM  model/weights.bin\n M train.py\n"
    );
    assert!(ok(&r.root, &["status"]).starts_with("On branch main\n"));

    ok(&r.root, &["checkout", "main", "--", "model/weights.bin"]);
    assert_eq!(read(&r.root, "model/weights.bin"), "v2");
    assert_eq!(read(&r.root, "model/config.json"), "v1");
}

#[test]
fn paths_are_taken_from_the_current_directory() {
    let r = two_versions();
    let model = r.root.join("model");
    ok(&model, &["checkout", "HEAD~1", "--", "config.json"]);
    assert_eq!(read(&r.root, "model/config.json"), "v1");
    assert_eq!(read(&r.root, "model/weights.bin"), "v2");
    ok(&model, &["checkout", "HEAD~1", "--", "."]);
    assert_eq!(read(&r.root, "model/weights.bin"), "v1");
    assert_eq!(read(&r.root, "train.py"), "v2");
    let outside = fails(&model, &["checkout", "HEAD~1", "--", "../.."]);
    assert!(outside.contains("is outside the repository"), "{outside}");
}

#[test]
fn a_path_the_version_lacks_changes_nothing() {
    let r = two_versions();
    let err = fails(
        &r.root,
        &["checkout", "HEAD~1", "--", "model", "model/extra.txt"],
    );
    assert!(err.contains("model/extra.txt is not in HEAD~1"), "{err}");
    assert_eq!(read(&r.root, "model/config.json"), "v2");
    assert!(ok(&r.root, &["status"]).contains("working tree clean"));
    let err = fails(&r.root, &["checkout", "nosuchrev", "--", "model"]);
    assert!(err.contains("nosuchrev"), "{err}");
}

#[test]
fn changes_and_untracked_files_in_the_way_stop_it_without_force() {
    let r = two_versions();
    fs::write(r.root.join("model/config.json"), "edited").unwrap();
    let err = fails(&r.root, &["checkout", "HEAD~1", "--", "model"]);
    assert!(
        err.contains("model/config.json has changes not staged for commit; stage or commit them first, or pass --force"),
        "{err}"
    );
    assert_eq!(read(&r.root, "model/weights.bin"), "v2");
    ok(&r.root, &["checkout", "HEAD~1", "--", "model/weights.bin"]);
    assert_eq!(read(&r.root, "model/config.json"), "edited");
    ok(&r.root, &["checkout", "--force", "HEAD~1", "--", "model"]);
    assert_eq!(read(&r.root, "model/config.json"), "v1");

    fs::write(r.root.join("model/config.json"), "staged").unwrap();
    ok(&r.root, &["add", "model/config.json"]);
    ok(&r.root, &["checkout", "main", "--", "model/config.json"]);
    assert_eq!(read(&r.root, "model/config.json"), "v2");

    ok(&r.root, &["checkout", "--force", "main"]);
    ok(&r.root, &["branch", "later"]);
    fs::write(r.root.join("notes.txt"), "committed").unwrap();
    ok(&r.root, &["add", "notes.txt"]);
    ok(&r.root, &["commit", "-m", "Notes"]);
    ok(&r.root, &["switch", "later"]);
    fs::write(r.root.join("notes.txt"), "untracked").unwrap();
    let err = fails(&r.root, &["checkout", "main", "--", "notes.txt"]);
    assert!(
        err.contains("notes.txt is not tracked and would be overwritten"),
        "{err}"
    );
    assert_eq!(read(&r.root, "notes.txt"), "untracked");
}

#[test]
fn a_deleted_file_comes_back_without_force() {
    let r = two_versions();
    fs::remove_file(r.root.join("train.py")).unwrap();
    ok(&r.root, &["checkout", "HEAD", "--", "train.py"]);
    assert_eq!(read(&r.root, "train.py"), "v2");
    assert!(ok(&r.root, &["status"]).contains("working tree clean"));
}

#[test]
fn a_path_that_changed_kind_replaces_the_tracked_files_in_its_place() {
    let r = two_versions();
    ok(&r.root, &["switch", "-c", "flat"]);
    fs::remove_dir_all(r.root.join("model")).unwrap();
    fs::write(r.root.join("model"), "one file").unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Flat"]);
    ok(&r.root, &["switch", "main"]);
    ok(&r.root, &["checkout", "flat", "--", "model"]);
    assert_eq!(read(&r.root, "model"), "one file");
    assert_eq!(
        ok(&r.root, &["status", "-s"]),
        "A  model\nD  model/config.json\nD  model/extra.txt\nD  model/weights.bin\n"
    );
    ok(&r.root, &["checkout", "main", "--", "model/config.json"]);
    assert_eq!(read(&r.root, "model/config.json"), "v2");
    assert!(!r.root.join("model/weights.bin").exists());
}

#[test]
fn only_the_paths_named_come_from_the_remote() {
    let (_dir, ana, bo, _) = remote_pair();
    fs::create_dir(ana.join("ckpt")).unwrap();
    let model = noise(6 << 20, 11);
    fs::write(ana.join("ckpt/model.bin"), &model).unwrap();
    fs::write(ana.join("ckpt/config.json"), "{\"layers\": 12}\n").unwrap();
    ok(&ana, &["run", "-o", "ckpt", "--", "true"]);
    let run = newest_run(&ana);
    ok(&ana, &["push"]);
    ok(&bo, &["fetch"]);

    let before = objects(&bo);
    ok(&bo, &["checkout", &run, "--", "ckpt/config.json"]);
    assert_eq!(objects(&bo), before + 1);
    assert_eq!(read(&bo, "ckpt/config.json"), "{\"layers\": 12}\n");
    assert!(!bo.join("ckpt/model.bin").exists());
    assert!(ok(&bo, &["status"]).starts_with("On branch main\n"));

    ok(&bo, &["checkout", &run, "--", "ckpt"]);
    assert!(objects(&bo) > before + 2);
    assert_eq!(fs::read(bo.join("ckpt/model.bin")).unwrap(), model);
}

#[test]
fn an_output_comes_even_when_the_runs_edits_stayed_elsewhere() {
    let (_dir, ana, bo, _) = remote_pair();
    fs::write(ana.join("config.yaml"), "lr: 9e-9\n").unwrap();
    let score = "printf 'acc=%s\\n' 0.91 > scores.txt";
    ok(&ana, &["run", "-o", "scores.txt", "--", "sh", "-c", score]);
    let run = newest_run(&ana);
    ok(&ana, &["push"]);
    ok(&bo, &["fetch"]);

    ok(&bo, &["checkout", &run, "--", "scores.txt"]);
    assert_eq!(read(&bo, "scores.txt"), "acc=0.91\n");
    let err = fails(&bo, &["checkout", &run, "--", "config.yaml"]);
    assert!(
        err.contains(&format!(
            "run {run} ran on uncommitted edits to config.yaml"
        )),
        "{err}"
    );
    assert_eq!(read(&bo, "config.yaml"), "lr: 1e-3\n");
}

#[test]
fn a_run_gives_its_outputs_or_the_files_it_ran_on() {
    let r = two_versions();
    let train = "mkdir -p out && echo weights > out/model.bin && echo '{}' > out/config.json";
    ok(&r.root, &["run", "-o", "out", "--", "sh", "-c", train]);
    let kept = newest_run(&r.root);
    fs::remove_dir_all(r.root.join("out")).unwrap();
    let said = said(&r.root, &["checkout", &kept, "--", "out/config.json"]);
    assert_eq!(
        said,
        format!("checked out 1 file (3 B) from the outputs of run {kept}\n")
    );
    assert_eq!(read(&r.root, "out/config.json"), "{}\n");
    assert!(!r.root.join("out/model.bin").exists());

    fs::write(r.root.join("train.py"), "edited for the run").unwrap();
    ok(&r.root, &["run", "--", "true"]);
    let edited = newest_run(&r.root);
    ok(&r.root, &["checkout", "--force", "main", "--", "train.py"]);
    ok(&r.root, &["checkout", &edited, "--", "train.py"]);
    assert_eq!(read(&r.root, "train.py"), "edited for the run");
    let err = fails(&r.root, &["checkout", &edited, "--", "ckpt"]);
    assert!(
        err.contains(&format!("ckpt is not in the files run {edited} ran on")),
        "{err}"
    );
}
