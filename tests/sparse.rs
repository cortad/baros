mod common;

use std::fs::{self, File};
use std::os::unix::fs::{FileExt, MetadataExt};

use common::*;

/// Bug hunt #11: a 700 MB sparse file holding 28 KB of data was added in a second and stored in
/// 12 MB, and checkout then wrote every byte. Here 64 MiB holding 28 KiB.
#[test]
fn a_sparse_file_stays_sparse_on_checkout() {
    let r = repo();
    let path = r.root.join("data.lmdb");
    let file = File::create(&path).unwrap();
    file.set_len(64 << 20).unwrap();
    file.write_all_at(&noise(28 << 10, 7), 40 << 20).unwrap();
    drop(file);
    let bytes = fs::read(&path).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Preallocated"]);

    fs::remove_file(&path).unwrap();
    ok(&r.root, &["checkout", "--force", "main"]);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let allocated = fs::metadata(&path).unwrap().blocks() * 512;
    assert!(
        allocated < 16 << 20,
        "{allocated} bytes allocated for 64 MiB holding 28 KiB"
    );
}
