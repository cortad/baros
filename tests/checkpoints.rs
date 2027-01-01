mod common;

use std::fs;
use std::path::Path;

use common::*;

const VERSIONS: u32 = 8;

/// A 3 MiB checkpoint of fp32 weights in which every weight moves a little each version.
fn checkpoint(version: u32) -> Vec<u8> {
    (0..3 << 18)
        .flat_map(|i| {
            let x = i as f32;
            let w = (x * 0.618).sin() * 0.05 + version as f32 * (x * 1.7).cos() * 2e-4;
            w.to_le_bytes()
        })
        .collect()
}

fn deltas(objects: &Path) -> usize {
    fs::read_dir(objects)
        .unwrap()
        .flat_map(|d| fs::read_dir(d.unwrap().path()).unwrap())
        .filter(|f| {
            f.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|e| e == "delta")
        })
        .count()
}

#[test]
fn a_checkpoint_series_is_stored_as_deltas_and_every_version_checks_out() {
    let r = repo();
    for version in 0..VERSIONS {
        fs::write(r.root.join("model.safetensors"), checkpoint(version)).unwrap();
        ok(&r.root, &["add", "model.safetensors"]);
        ok(&r.root, &["commit", "-m", &format!("Step {version}")]);
    }
    assert!(deltas(&r.root.join(".baros/objects")) > 0);

    for version in 0..VERSIONS {
        let rev = format!("main~{}", VERSIONS - 1 - version);
        ok(&r.root, &["checkout", &rev]);
        let on_disk = fs::read(r.root.join("model.safetensors")).unwrap();
        assert!(on_disk == checkpoint(version), "version {version} differs");
        assert_eq!(ok(&r.root, &["status", "-s"]), "");
    }
}

#[test]
fn core_deltas_false_stores_every_version_whole() {
    let r = repo();
    ok(&r.root, &["config", "core.deltas", "false"]);
    for version in 0..3 {
        fs::write(r.root.join("model.safetensors"), checkpoint(version)).unwrap();
        ok(&r.root, &["add", "model.safetensors"]);
        ok(&r.root, &["commit", "-m", &format!("Step {version}")]);
    }
    assert_eq!(deltas(&r.root.join(".baros/objects")), 0);

    ok(&r.root, &["config", "core.deltas", "no"]);
    fs::write(r.root.join("model.safetensors"), checkpoint(3)).unwrap();
    let refused = fails(&r.root, &["add", "model.safetensors"]);
    assert!(
        refused.contains("core.deltas is true or false"),
        "{refused}"
    );
}

#[test]
fn a_remote_gets_whole_objects_and_a_clone_checks_out_every_version() {
    let dir = tempfile::tempdir().unwrap();
    let (ana, shared) = (dir.path().join("ana"), dir.path().join("shared"));
    fs::create_dir(&ana).unwrap();
    ok(&ana, &["init"]);
    for version in 0..VERSIONS {
        fs::write(ana.join("model.safetensors"), checkpoint(version)).unwrap();
        ok(&ana, &["add", "."]);
        ok(&ana, &["commit", "-m", &format!("Step {version}")]);
    }
    let shared = shared.to_str().unwrap();
    ok(&ana, &["remote", "add", "origin", shared]);
    ok(&ana, &["push"]);
    assert!(deltas(&ana.join(".baros/objects")) > 0);
    assert_eq!(deltas(&Path::new(shared).join("objects")), 0);

    ok(dir.path(), &["clone", shared, "bo"]);
    let bo = dir.path().join("bo");
    for version in 0..VERSIONS {
        let rev = format!("main~{}", VERSIONS - 1 - version);
        ok(&bo, &["checkout", &rev]);
        let on_disk = fs::read(bo.join("model.safetensors")).unwrap();
        assert!(on_disk == checkpoint(version), "version {version} differs");
    }
}
