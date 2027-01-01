//! Times baros, git, git with LFS and DVC on the same files, and prints a Markdown table.
//!
//! `cargo bench` uses a 1 GiB checkpoint; set `BAROS_BENCH_MB` for another size, and
//! `BAROS_BASELINE` to add a column for another baros binary (see `support`). Tools that are not
//! installed are left out. Each tool works in its own temporary directory, deleted
//! before the next one starts. Every cell is the median of three repetitions, and the rows
//! that commit into an empty repository start each repetition from a new one.

use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use tempfile::TempDir;

#[path = "support/mod.rs"]
mod support;

use support::{Tool, installed, noise, run_all, seconds, size, stored, timed, tools, write_noise};

const SMALL_FILES: usize = 10_000;
const SMALL_SIZE: usize = 4096;
const EDIT: usize = 4096;
const REPEATS: usize = 3;

/// The checkpoint before the last edit and after it. Checking them out in turn replaces the
/// file every time.
const VERSIONS: [&str; 2] = ["main~1", "main"];

fn main() {
    let mb: usize = std::env::var("BAROS_BENCH_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1024);
    let tools: Vec<Tool> = tools().into_iter().filter(installed).collect();
    let columns: Vec<Vec<String>> = tools.iter().map(|tool| measure(tool, mb)).collect();
    let labels = [
        format!("add and commit a {} checkpoint", size(mb << 20)),
        "status with nothing changed".to_owned(),
        format!("add and commit after a {} edit", size(EDIT)),
        "bytes stored for that edit".to_owned(),
        "check out the previous version".to_owned(),
        format!("add and commit {SMALL_FILES} files of {}", size(SMALL_SIZE)),
        format!("status across {SMALL_FILES} unchanged files"),
    ];
    let names: Vec<&str> = tools.iter().map(|t| t.name).collect();
    println!(
        "| median of {REPEATS} repetitions | {} |",
        names.join(" | ")
    );
    println!("|---|{}", "---:|".repeat(names.len()));
    for (i, label) in labels.iter().enumerate() {
        let cells: Vec<&str> = columns.iter().map(|c| c[i].as_str()).collect();
        println!("| {label} | {} |", cells.join(" | "));
    }
}

fn measure(tool: &Tool, mb: usize) -> Vec<String> {
    let (add, dir) = first_commit(tool, "model.bin", |root| {
        write_noise(&root.join("model.bin"), mb << 20, 1);
    });
    let root = dir.path();
    let status = median_time(|_| run_all(root, &tool.status));
    let (saves, grown): (Vec<f64>, Vec<u64>) = repeat(|n| edit_and_save(tool, root, mb, n))
        .into_iter()
        .unzip();
    let previous = median_time(|n| run_all(root, &(tool.checkout)(VERSIONS[n % 2])));
    drop(dir);

    let (small, dir) = first_commit(tool, "shards", write_shards);
    let small_status = median_time(|_| run_all(dir.path(), &tool.status));

    vec![
        seconds(add),
        seconds(status),
        seconds(median(saves)),
        size(median(grown) as usize),
        seconds(previous),
        seconds(small),
        seconds(small_status),
    ]
}

/// Times saving `target` in a new repository that `fill` has written it into, once per
/// repetition, and returns the last repository for the rows measured in it.
fn first_commit(tool: &Tool, target: &str, fill: impl Fn(&Path)) -> (f64, TempDir) {
    let mut last: Option<TempDir> = None;
    let times = repeat(|_| {
        drop(last.take());
        let dir = tempfile::tempdir().unwrap();
        run_all(dir.path(), &tool.init);
        fill(dir.path());
        let time = timed(|| run_all(dir.path(), &(tool.save)(target)));
        last = Some(dir);
        time
    });
    (median(times), last.unwrap())
}

/// Writes new bytes over the middle of the checkpoint and saves it, returning how long the save
/// took and how much the store grew.
fn edit_and_save(tool: &Tool, root: &Path, mb: usize, n: usize) -> (f64, u64) {
    let before = stored(root, tool);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(root.join("model.bin"))
        .unwrap();
    file.seek(SeekFrom::Start((mb << 19) as u64)).unwrap();
    file.write_all(&noise(EDIT, u64::MAX - n as u64)).unwrap();
    drop(file);
    let time = timed(|| run_all(root, &(tool.save)("model.bin")));
    (time, stored(root, tool) - before)
}

fn write_shards(root: &Path) {
    for i in 0..SMALL_FILES {
        let sub = root.join("shards").join(format!("{:02}", i % 100));
        fs::create_dir_all(&sub).unwrap();
        fs::write(
            sub.join(format!("{i}.json")),
            noise(SMALL_SIZE, i as u64 + 3),
        )
        .unwrap();
    }
}

fn median_time(mut f: impl FnMut(usize)) -> f64 {
    median(repeat(|n| timed(|| f(n))))
}

fn repeat<T>(f: impl FnMut(usize) -> T) -> Vec<T> {
    (0..REPEATS).map(f).collect()
}

fn median<T: PartialOrd + Copy>(mut samples: Vec<T>) -> T {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    samples[samples.len() / 2]
}
