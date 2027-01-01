//! Stores and times baros, git, git with LFS and DVC on the workloads baros is built for, and
//! on the one it is not: many fine-tunes of one base model, a dataset that grows, and the
//! checkpoints of a real training run, full and with most layers frozen. Prints a Markdown
//! table. `BAROS_WORKLOAD_MB` sets the size of the base model and the dataset, 256 by default,
//! and `BAROS_BASELINE` adds a column for another baros binary (see `support`).
//!
//! Every row is one pass. What a tool stores is the same on every pass; the times vary from
//! pass to pass and much more from runner to runner, so they compare only within one run.

mod train;

#[path = "../support/mod.rs"]
mod support;

use std::fs::{self, OpenOptions};
use std::io::Write;

use support::{Tool, installed, noise, run_all, seconds, size, stored, timed, tools};
use train::{Model, Task};

const BLOCKS: usize = 24;
const TRAINED_BLOCKS: usize = 4;
const FINE_TUNES: usize = 20;
const APPENDS: usize = 10;
const CHECKPOINTS: usize = 10;
/// Models trained from different seeds. A frozen fine-tune changes less than a chunk, so what it
/// stores depends on where the nearest chunk boundary falls, which differs from model to model.
const MODELS: u64 = 4;
const STEPS_BETWEEN: usize = 20;
const SIZES: [usize; 5] = [256, 1024, 1024, 1024, 64];
const BATCH: usize = 32;
const RATE: f32 = 0.02;

fn main() {
    let mb: usize = std::env::var("BAROS_WORKLOAD_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(256);
    let models: Vec<Trained> = (1..=MODELS).map(real_checkpoints).collect();
    let tools: Vec<Tool> = tools().into_iter().filter(installed).collect();
    let columns: Vec<Vec<String>> = tools
        .iter()
        .map(|tool| measure(tool, mb, &models))
        .collect();
    let labels = [
        format!(
            "a {} model and {FINE_TUNES} fine-tunes of it, the last {TRAINED_BLOCKS} of {BLOCKS} blocks retrained: stored",
            size(mb << 20)
        ),
        "time to commit the base and every fine-tune".to_owned(),
        format!(
            "a {} dataset after {APPENDS} appends of {}: stored",
            size(mb << 20),
            size(mb << 16)
        ),
        "time to commit one append, median".to_owned(),
        format!(
            "{CHECKPOINTS} checkpoints of a real training run, {} each: stored, average of {MODELS} models",
            size(models[0].full[0].len())
        ),
        "stored for each new checkpoint, average".to_owned(),
        format!(
            "that model and {CHECKPOINTS} fine-tunes of it with all but its last layer frozen: stored, average of {MODELS} models"
        ),
        "stored for each new fine-tune, average".to_owned(),
    ];
    let names: Vec<&str> = tools.iter().map(|t| t.name).collect();
    println!("| one pass | {} |", names.join(" | "));
    println!("|---|{}", "---:|".repeat(names.len()));
    for (i, label) in labels.iter().enumerate() {
        let cells: Vec<&str> = columns.iter().map(|c| c[i].as_str()).collect();
        println!("| {label} | {} |", cells.join(" | "));
    }
}

fn measure(tool: &Tool, mb: usize, models: &[Trained]) -> Vec<String> {
    let (tunes_time, tunes_stored) = fine_tunes(tool, mb);
    let (append_time, grown_stored) = growing_dataset(tool, mb);
    let (full_stored, full_each) = average(models.iter().map(|m| versions(tool, &m.full)));
    let (frozen_stored, frozen_each) = average(models.iter().map(|m| versions(tool, &m.frozen)));
    vec![
        size(tunes_stored as usize),
        seconds(tunes_time),
        size(grown_stored as usize),
        seconds(append_time),
        size(full_stored as usize),
        size(full_each as usize),
        size(frozen_stored as usize),
        size(frozen_each as usize),
    ]
}

/// Commits a base model, then each fine-tune of it in turn. A fine-tune keeps the first blocks
/// exactly as the base has them and retrains the last ones, as fine-tunes that freeze most
/// layers do. Returns the time all the commits took and what the repository holds at the end.
fn fine_tunes(tool: &Tool, mb: usize) -> (f64, u64) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    run_all(root, &tool.init);
    let block = (mb << 20) / BLOCKS;
    let model = |tune: usize| -> Vec<u8> {
        let mut bytes = Vec::with_capacity(block * BLOCKS);
        for b in 0..BLOCKS {
            let retrained = tune > 0 && b >= BLOCKS - TRAINED_BLOCKS;
            let seed = if retrained { tune * BLOCKS + b } else { b };
            bytes.extend_from_slice(&noise(block, seed as u64 + 7));
        }
        bytes
    };
    let mut time = 0.0;
    for tune in 0..=FINE_TUNES {
        fs::write(root.join("model.bin"), model(tune)).unwrap();
        time += timed(|| run_all(root, &(tool.save)("model.bin")));
    }
    (time, stored(root, tool))
}

/// Commits a dataset, then appends to it and commits again, the way a log of examples grows.
/// Returns the median time of an append's commit and what the repository holds at the end.
fn growing_dataset(tool: &Tool, mb: usize) -> (f64, u64) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    run_all(root, &tool.init);
    let path = root.join("data.bin");
    fs::write(&path, noise(mb << 20, 11)).unwrap();
    run_all(root, &(tool.save)("data.bin"));
    let mut times = Vec::new();
    for n in 0..APPENDS {
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&noise(mb << 16, 100 + n as u64)).unwrap();
        drop(file);
        times.push(timed(|| run_all(root, &(tool.save)("data.bin"))));
    }
    times.sort_by(f64::total_cmp);
    (times[times.len() / 2], stored(root, tool))
}

/// Commits each checkpoint in turn. Returns what the repository holds at the end, and how much
/// it grew for each checkpoint after the first, on average.
fn versions(tool: &Tool, checkpoints: &[Vec<u8>]) -> (u64, u64) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    run_all(root, &tool.init);
    let mut first = 0;
    for (i, checkpoint) in checkpoints.iter().enumerate() {
        fs::write(root.join("model.bin"), checkpoint).unwrap();
        run_all(root, &(tool.save)("model.bin"));
        if i == 0 {
            first = stored(root, tool);
        }
    }
    let total = stored(root, tool);
    (total, (total - first) / (checkpoints.len() as u64 - 1))
}

/// The checkpoints of one model, trained from scratch and then fine-tuned with its early layers
/// frozen.
struct Trained {
    full: Vec<Vec<u8>>,
    /// The trained model, followed by one checkpoint per fine-tune.
    frozen: Vec<Vec<u8>>,
}

/// Trains the model from `seed` and keeps a checkpoint every few steps. Then fine-tunes the
/// result on new tasks with every layer but the last frozen, keeping one checkpoint per task.
fn real_checkpoints(seed: u64) -> Trained {
    let mut model = Model::new(&SIZES, seed);
    let mut task = Task::new(SIZES[0], SIZES[SIZES.len() - 1], seed << 32 | 1);
    let mut full = Vec::new();
    for _ in 0..CHECKPOINTS {
        for _ in 0..STEPS_BETWEEN {
            let (x, y) = task.batch(BATCH);
            model.step(&x, &y, BATCH, RATE, 0);
        }
        full.push(model.checkpoint());
    }
    let last = model.layers() - 1;
    let frozen = std::iter::once(model.checkpoint())
        .chain((0..CHECKPOINTS).map(|n| {
            let mut tuned = model.clone();
            let mut new_task = Task::new(
                SIZES[0],
                SIZES[SIZES.len() - 1],
                seed << 32 | (2 + n as u64),
            );
            for _ in 0..STEPS_BETWEEN {
                let (x, y) = new_task.batch(BATCH);
                tuned.step(&x, &y, BATCH, RATE, last);
            }
            tuned.checkpoint()
        }))
        .collect();
    Trained { full, frozen }
}

/// The mean of each half of `pairs`.
fn average(pairs: impl Iterator<Item = (u64, u64)>) -> (u64, u64) {
    let (mut n, mut a, mut b) = (0, 0, 0);
    for (x, y) in pairs {
        (n, a, b) = (n + 1, a + x, b + y);
    }
    (a / n, b / n)
}
