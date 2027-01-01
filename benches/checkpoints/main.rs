//! Trains a small GPT from scratch, saving a checkpoint every few steps in safetensors and in
//! PyTorch's format, then commits each series to baros, git, git with LFS and DVC: every
//! checkpoint over the one before at the same path, as a training loop overwrites its latest
//! checkpoint. Prints a Markdown table of what each tool stored and how long commits and
//! checkouts took. Every checkout is compared with the checkpoint byte for byte.
//!
//! `BAROS_BENCH_CHECKPOINTS` (10) and `BAROS_BENCH_STEPS` (steps between checkpoints, 100) set
//! the run's length. The model trains on the bytes of the Rust sources under `src`, so a run at
//! another commit trains on slightly different text. Tools that are not installed are left out,
//! and each works in a temporary directory deleted before the next one starts.
//! `BAROS_BASELINE=<path to a baros binary>` adds a column for that binary, to compare a change
//! with the version before it. Times compare only within one run. `BAROS_BENCH_SERIES=<dir>`
//! writes the checkpoints there and keeps them, to load them in other tools afterwards.

mod formats;
mod gpt;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use gpt::{Config, Gpt, Rng};

const CONFIG: Config = Config {
    ctx: 64,
    dim: 160,
    layers: 4,
    heads: 4,
    batch: 8,
};

struct Format {
    name: &'static str,
    file: &'static str,
    write: fn(&Gpt) -> Vec<u8>,
}

const FORMATS: [Format; 2] = [
    Format {
        name: "safetensors, weights",
        file: "model.safetensors",
        write: formats::safetensors,
    },
    Format {
        name: "PyTorch, weights and Adam state",
        file: "model.pt",
        write: formats::pytorch,
    },
];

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
    /// The binary that runs steps starting with `baros`.
    baros: PathBuf,
    init: Steps,
    save: fn(&str) -> Steps,
    checkout: fn(&str) -> Steps,
    store: &'static [&'static str],
}

fn tools() -> Vec<Tool> {
    let built = PathBuf::from(env!("CARGO_BIN_EXE_baros"));
    let baros = |name, binary: PathBuf| Tool {
        name,
        needs: "baros",
        baros: binary,
        init: steps(&["baros init"]),
        save: |file| steps(&[&format!("baros add {file}"), "baros commit -m v"]),
        checkout: |rev| steps(&[&format!("baros checkout {rev}")]),
        store: &[".baros"],
    };
    let git = |name, needs, init: &[&str]| Tool {
        name,
        needs,
        baros: PathBuf::new(),
        init: steps(init),
        save: |file| steps(&[&format!("git add {file}"), "git commit -q -m v"]),
        checkout: |rev| steps(&[&format!("git checkout -q {rev}")]),
        store: &[".git"],
    };
    let mut tools = vec![baros("baros", built)];
    if let Some(baseline) = std::env::var_os("BAROS_BASELINE") {
        let path = std::path::absolute(baseline).unwrap();
        if !path.is_file() {
            eprintln!("BAROS_BASELINE {} is no file", path.display());
        }
        tools.push(baros("baros (baseline)", path));
    }
    tools.push(git("git", "git", &["git init -q -b main"]));
    tools.push(git(
        "git with LFS",
        "git-lfs",
        &[
            "git init -q -b main",
            "git lfs install --local",
            "git lfs track *.safetensors *.pt",
            "git add .gitattributes",
        ],
    ));
    tools.push(Tool {
        name: "DVC",
        needs: "dvc",
        baros: PathBuf::new(),
        init: steps(&["git init -q -b main", "dvc init -q"]),
        save: |file| {
            steps(&[
                &format!("dvc add -q {file}"),
                &format!("git add {file}.dvc .gitignore"),
                "git commit -q -m v",
            ])
        },
        checkout: |rev| steps(&[&format!("git checkout -q {rev}"), "dvc checkout -q"]),
        store: &[".dvc/cache", ".git"],
    });
    tools
}

fn main() {
    let checkpoints = setting("BAROS_BENCH_CHECKPOINTS", 10);
    let every = setting("BAROS_BENCH_STEPS", 100);
    let temp = tempfile::tempdir().unwrap();
    let series = match std::env::var_os("BAROS_BENCH_SERIES") {
        Some(dir) => PathBuf::from(dir),
        None => temp.path().to_owned(),
    };
    fs::create_dir_all(&series).unwrap();
    let trained = train(&series, checkpoints, every);
    let tools: Vec<Tool> = tools().into_iter().filter(installed).collect();

    println!("{trained}\n");
    let names: Vec<&str> = tools.iter().map(|t| t.name).collect();
    println!("| {checkpoints} checkpoints | {} |", names.join(" | "));
    println!("|---|{}", "---:|".repeat(names.len()));
    for format in &FORMATS {
        let size = fs::metadata(checkpoint(&series, format, 0)).unwrap().len();
        let columns: Vec<Row> = tools
            .iter()
            .map(|tool| measure(tool, format, &series, checkpoints))
            .collect();
        let row = |label: &str, cell: fn(&Row) -> String| {
            let cells: Vec<String> = columns.iter().map(cell).collect();
            println!("| {label} | {} |", cells.join(" | "));
        };
        let all = self::size(size * checkpoints as u64);
        row(
            &format!(
                "{}, {} each, {all} in all: stored",
                format.name,
                self::size(size)
            ),
            |r| self::size(r.stored),
        );
        row("time to commit a checkpoint, median", |r| {
            seconds(median(r.commits.clone()))
        });
        row("time to check out a version, median", |r| {
            seconds(median(r.checkouts.clone()))
        });
        row("time to check out a version, slowest", |r| {
            seconds(r.checkouts.iter().copied().fold(0.0, f64::max))
        });
    }
}

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// The learning rate at `step` of `steps`, as nanoGPT schedules it for a small character-level
/// model: a linear warmup, then a cosine decay to a tenth of the peak.
fn learning_rate(step: usize, steps: usize) -> f32 {
    const PEAK: f32 = 1e-3;
    const WARMUP: usize = 100;
    if step < WARMUP {
        return PEAK * (step + 1) as f32 / (WARMUP + 1) as f32;
    }
    let ratio = (step - WARMUP) as f32 / (steps - WARMUP).max(1) as f32;
    let coeff = 0.5 * (1.0 + (std::f32::consts::PI * ratio.min(1.0)).cos());
    PEAK / 10.0 + coeff * (PEAK - PEAK / 10.0)
}

/// Trains the model, writing checkpoint `k` in every format after `(k + 1) * every` steps.
/// Returns a line that describes the run.
fn train(dir: &Path, checkpoints: usize, every: usize) -> String {
    let text = corpus(Path::new(env!("CARGO_MANIFEST_DIR")));
    let mut gpt = Gpt::new(CONFIG, 7);
    let mut rng = Rng::new(1);
    let started = Instant::now();
    let (mut first, mut last) = (None, 0.0);
    for k in 0..checkpoints {
        for step in k * every..(k + 1) * every {
            let windows: Vec<&[u8]> = (0..CONFIG.batch)
                .map(|_| {
                    let at = rng.below(text.len() - CONFIG.ctx - 1);
                    &text[at..=at + CONFIG.ctx]
                })
                .collect();
            last = gpt.train_step(&windows, learning_rate(step, checkpoints * every));
            first.get_or_insert(last);
        }
        for format in &FORMATS {
            fs::write(checkpoint(dir, format, k), (format.write)(&gpt)).unwrap();
        }
    }
    format!(
        "A GPT of {} parameters ({} layers, {} dimensions, {} heads, context {}) trained from \
         scratch on {} of text for {} steps in {}, saved every {every} steps; loss went from \
         {:.2} to {last:.2}.",
        gpt.params.len(),
        CONFIG.layers,
        CONFIG.dim,
        CONFIG.heads,
        CONFIG.ctx,
        size(text.len() as u64),
        gpt.step,
        seconds(started.elapsed().as_secs_f64()),
        first.unwrap_or(0.0),
    )
}

/// The bytes of the Rust sources under `src`, in a fixed order.
fn corpus(root: &Path) -> Vec<u8> {
    let mut files = Vec::new();
    let mut dirs = vec![root.join("src")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files.iter().flat_map(|f| fs::read(f).unwrap()).collect()
}

fn checkpoint(dir: &Path, format: &Format, k: usize) -> PathBuf {
    dir.join(format!("{k:03}-{}", format.file))
}

struct Row {
    stored: u64,
    commits: Vec<f64>,
    checkouts: Vec<f64>,
}

/// Commits every checkpoint of one format over the last, then checks out each version from the
/// oldest to the newest, so that every checkout replaces the file.
fn measure(tool: &Tool, format: &Format, series: &Path, checkpoints: usize) -> Row {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    run_all(tool, root, &tool.init);
    let commits = (0..checkpoints)
        .map(|k| {
            fs::copy(checkpoint(series, format, k), root.join(format.file)).unwrap();
            timed(|| run_all(tool, root, &(tool.save)(format.file)))
        })
        .collect();
    let stored = tool.store.iter().map(|d| du(&root.join(d))).sum();
    let checkouts = (0..checkpoints)
        .map(|k| {
            let rev = format!("main~{}", checkpoints - 1 - k);
            let time = timed(|| run_all(tool, root, &(tool.checkout)(&rev)));
            let expected = fs::read(checkpoint(series, format, k)).unwrap();
            assert!(
                fs::read(root.join(format.file)).unwrap() == expected,
                "{} checked out another {} for {rev}",
                tool.name,
                format.file
            );
            time
        })
        .collect();
    Row {
        stored,
        commits,
        checkouts,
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

fn run_all(tool: &Tool, dir: &Path, steps: &Steps) {
    for argv in steps {
        let program = if argv[0] == "baros" {
            tool.baros.as_os_str()
        } else {
            argv[0].as_ref()
        };
        let out = Command::new(program)
            .args(&argv[1..])
            .current_dir(dir)
            .env("BAROS_AUTHOR_NAME", "bench")
            .env("BAROS_AUTHOR_EMAIL", "bench@example.com")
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

fn timed(f: impl FnOnce()) -> f64 {
    let start = Instant::now();
    f();
    start.elapsed().as_secs_f64()
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

fn seconds(s: f64) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else {
        format!("{s:.2} s")
    }
}

fn size(bytes: u64) -> String {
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
