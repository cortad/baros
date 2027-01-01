//! Times baros, git, git with LFS and DVC on the same files, and prints a Markdown table.
//!
//! `cargo bench` uses a 1 GiB checkpoint; set `BAROS_BENCH_MB` for another size. Tools that
//! are not installed are left out. Each tool works in its own temporary directory, deleted
//! before the next one starts.

use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

const SMALL_FILES: usize = 10_000;
const SMALL_SIZE: usize = 4096;
const EDIT: usize = 4096;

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
    previous: Steps,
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
            previous: steps(&["baros checkout HEAD~1"]),
            store: &[".baros"],
        },
        Tool {
            name: "git",
            needs: "git",
            init: steps(&["git init -q"]),
            save: |_| steps(&["git add .", "git commit -q -m v"]),
            status: steps(&["git status -s"]),
            previous: steps(&["git checkout -q HEAD~1"]),
            store: &[".git"],
        },
        Tool {
            name: "git with LFS",
            needs: "git-lfs",
            init: steps(&[
                "git init -q",
                "git lfs install --local",
                "git lfs track *.bin",
            ]),
            save: |_| steps(&["git add .", "git commit -q -m v"]),
            status: steps(&["git status -s"]),
            previous: steps(&["git checkout -q HEAD~1"]),
            store: &[".git"],
        },
        Tool {
            name: "DVC",
            needs: "dvc",
            init: steps(&["git init -q", "dvc init -q"]),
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
            previous: steps(&["git checkout -q HEAD~1", "dvc checkout -q"]),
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
    println!("| | {} |", names.join(" | "));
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
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    run_all(root, &tool.init);
    write_noise(&root.join("model.bin"), mb << 20, 1);

    let add = timed(|| run_all(root, &(tool.save)("model.bin")));
    let status = median(|| run_all(root, &tool.status));

    let before = stored(root, tool);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(root.join("model.bin"))
        .unwrap();
    file.seek(SeekFrom::Start((mb << 19) as u64)).unwrap();
    file.write_all(&noise(EDIT, u64::MAX)).unwrap();
    drop(file);
    let readd = timed(|| run_all(root, &(tool.save)("model.bin")));
    let edit = stored(root, tool) - before;
    let previous = timed(|| run_all(root, &tool.previous));
    drop(dir);

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    run_all(root, &tool.init);
    for i in 0..SMALL_FILES {
        let sub = root.join("shards").join(format!("{:02}", i % 100));
        fs::create_dir_all(&sub).unwrap();
        fs::write(
            sub.join(format!("{i}.json")),
            noise(SMALL_SIZE, i as u64 + 3),
        )
        .unwrap();
    }
    let small = timed(|| run_all(root, &(tool.save)("shards")));
    let small_status = median(|| run_all(root, &tool.status));

    vec![
        seconds(add),
        seconds(status),
        seconds(readd),
        size(edit as usize),
        seconds(previous),
        seconds(small),
        seconds(small_status),
    ]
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

fn median(mut f: impl FnMut()) -> f64 {
    let mut samples: Vec<f64> = (0..5).map(|_| timed(&mut f)).collect();
    samples.sort_by(f64::total_cmp);
    samples[2]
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
