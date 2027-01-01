//! Times baros, git, git with LFS and DVC on the same files, and prints a Markdown table.
//!
//! `cargo bench` uses a 1 GiB checkpoint; set `BAROS_BENCH_MB` for another size. Tools that
//! are not installed are left out. Each tool works in its own temporary directory, deleted
//! before the next one starts. Every cell is the median of three repetitions, and the rows
//! that commit into an empty repository start each repetition from a new one.

use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use tempfile::TempDir;

const SMALL_FILES: usize = 10_000;
const SMALL_SIZE: usize = 4096;
const EDIT: usize = 4096;
const REPEATS: usize = 3;

/// The checkpoint before the last edit and after it. Checking them out in turn replaces the
/// file every time.
const VERSIONS: [&str; 2] = ["main~1", "main"];

type Steps = Vec<Vec<String>>;

fn steps(lines: &[&str]) -> Steps {
    lines
        .iter()
        .map(|line| line.split(' ').map(str::to_owned).collect())
        .collect()
}

struct Tool {
    name: &'static str,
    needs: &'static str,
    init: Steps,
    save: fn(&str) -> Steps,
    status: Steps,
    checkout: fn(&str) -> Steps,
    store: &'static [&'static str],
}

fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "baros",
            needs: "baros",
            init: steps(&["baros init"]),
            save: |_| steps(&["baros add .", "baros commit -m v"]),
            status: steps(&["baros status -s"]),
            checkout: |rev| steps(&[&format!("baros checkout {rev}")]),
            store: &[".baros"],
        },
        Tool {
            name: "git",
            needs: "git",
            init: steps(&["git init -q -b main"]),
            save: |_| steps(&["git add .", "git commit -q -m v"]),
            status: steps(&["git status -s"]),
            checkout: |rev| steps(&[&format!("git checkout -q {rev}")]),
            store: &[".git"],
        },
        Tool {
            name: "git with LFS",
            needs: "git-lfs",
            init: steps(&[
                "git init -q -b main",
                "git lfs install --local",
                "git lfs track *.bin",
            ]),
            save: |_| steps(&["git add .", "git commit -q -m v"]),
            status: steps(&["git status -s"]),
            checkout: |rev| steps(&[&format!("git checkout -q {rev}")]),
            store: &[".git"],
        },
        Tool {
            name: "DVC",
            needs: "dvc",
            init: steps(&["git init -q -b main", "dvc init -q"]),
            save: |target| {
                let dvc_file = format!("{target}.dvc");
                vec![
                    vec!["dvc".into(), "add".into(), "-q".into(), target.into()],
                    vec!["git".into(), "add".into(), dvc_file, ".gitignore".into()],
                    vec![
                        "git".into(),
                        "commit".into(),
                        "-q".into(),
                        "-m".into(),
                        "v".into(),
                    ],
                ]
            },
            status: steps(&["dvc status"]),
            checkout: |rev| steps(&[&format!("git checkout -q {rev}"), "dvc checkout -q"]),
            store: &[".dvc/cache", ".git"],
        },
    ]
}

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

fn installed(tool: &Tool) -> bool {
    tool.needs == "baros"
        || match tool.needs {
            "git-lfs" => Command::new("git").args(["lfs", "version"]).output(),
            program => Command::new(program).arg("--version").output(),
        }
        .is_ok_and(|o| o.status.success())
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

fn run_all(dir: &Path, steps: &Steps) {
    for argv in steps {
        let program = if argv[0] == "baros" {
            env!("CARGO_BIN_EXE_baros")
        } else {
            &argv[0]
        };
        let out = Command::new(program)
            .args(&argv[1..])
            .current_dir(dir)
            .env("BAROS_AUTHOR_NAME", "bench")
            .env("GIT_AUTHOR_NAME", "bench")
            .env("GIT_AUTHOR_EMAIL", "bench@example.com")
            .env("GIT_COMMITTER_NAME", "bench")
            .env("GIT_COMMITTER_EMAIL", "bench@example.com")
            .env("DVC_NO_ANALYTICS", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{argv:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn stored(root: &Path, tool: &Tool) -> u64 {
    tool.store.iter().map(|dir| du(&root.join(dir))).sum()
}

fn timed(f: impl FnOnce()) -> f64 {
    let start = Instant::now();
    f();
    start.elapsed().as_secs_f64()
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

fn seconds(s: f64) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else {
        format!("{s:.2} s")
    }
}

fn size(bytes: usize) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GiB", b as f64 / f64::from(1 << 30)),
        b if b >= 1 << 20 => format!("{:.1} MiB", b as f64 / f64::from(1 << 20)),
        b => format!("{} KiB", b >> 10),
    }
}

fn du(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    fs::read_dir(path)
        .unwrap()
        .map(|e| du(&e.unwrap().path()))
        .sum()
}

fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.extend_from_slice(&state.to_le_bytes());
    }
    out.truncate(len);
    out
}

fn write_noise(path: &Path, len: usize, seed: u64) {
    let mut file = File::create(path).unwrap();
    let block = 8 << 20;
    for i in 0..len.div_ceil(block) {
        file.write_all(&noise(block.min(len - i * block), seed + i as u64))
            .unwrap();
    }
}
