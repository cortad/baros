//! What both benchmarks share: the tools they compare, how each one saves and checks out, and
//! the helpers that run them and measure what they store. `BAROS_BASELINE` names another baros
//! binary, absolute or relative to the crate root, where cargo runs benchmarks, measured as
//! "baros (baseline)" beside the one being built.
#![allow(dead_code)]

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

pub type Steps = Vec<Vec<String>>;

pub fn steps(lines: &[&str]) -> Steps {
    lines
        .iter()
        .map(|line| line.split(' ').map(str::to_owned).collect())
        .collect()
}

pub struct Tool {
    pub name: &'static str,
    pub needs: &'static str,
    pub init: Steps,
    pub save: fn(&str) -> Steps,
    pub status: Steps,
    pub checkout: fn(&str) -> Steps,
    pub store: &'static [&'static str],
}

pub fn tools() -> Vec<Tool> {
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
            name: "baros (baseline)",
            needs: "baros-baseline",
            init: steps(&["baros-baseline init"]),
            save: |_| steps(&["baros-baseline add .", "baros-baseline commit -m v"]),
            status: steps(&["baros-baseline status -s"]),
            checkout: |rev| steps(&[&format!("baros-baseline checkout {rev}")]),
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

/// The other baros binary `BAROS_BASELINE` names, made absolute, since every tool runs with its
/// own temporary repository as the working directory.
fn baseline() -> Option<PathBuf> {
    let named = std::env::var_os("BAROS_BASELINE")?;
    let found = fs::canonicalize(&named).ok().filter(|path| path.is_file());
    if found.is_none() {
        eprintln!(
            "BAROS_BASELINE names {}, which is no file here; measuring without a baseline",
            Path::new(&named).display()
        );
    }
    found
}

/// Whether a tool can run here. `baros (baseline)` is another build of baros, measured beside this
/// one on the same machine, and runs when `BAROS_BASELINE` names its binary.
pub fn installed(tool: &Tool) -> bool {
    match tool.needs {
        "baros" => true,
        "baros-baseline" => baseline().is_some(),
        "git-lfs" => Command::new("git")
            .args(["lfs", "version"])
            .output()
            .is_ok_and(|o| o.status.success()),
        program => Command::new(program)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success()),
    }
}

pub fn run_all(dir: &Path, steps: &Steps) {
    for argv in steps {
        let program: PathBuf = match argv[0].as_str() {
            "baros" => env!("CARGO_BIN_EXE_baros").into(),
            "baros-baseline" => baseline().unwrap(),
            other => other.into(),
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

pub fn stored(root: &Path, tool: &Tool) -> u64 {
    tool.store.iter().map(|dir| du(&root.join(dir))).sum()
}

pub fn timed(f: impl FnOnce()) -> f64 {
    let start = Instant::now();
    f();
    start.elapsed().as_secs_f64()
}

pub fn seconds(s: f64) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else {
        format!("{s:.2} s")
    }
}

pub fn size(bytes: usize) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GiB", b as f64 / f64::from(1 << 30)),
        b if b >= 1 << 20 => format!("{:.1} MiB", b as f64 / f64::from(1 << 20)),
        b => format!("{} KiB", b >> 10),
    }
}

pub fn du(path: &Path) -> u64 {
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

pub fn noise(len: usize, seed: u64) -> Vec<u8> {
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

pub fn write_noise(path: &Path, len: usize, seed: u64) {
    let mut file = File::create(path).unwrap();
    let block = 8 << 20;
    for i in 0..len.div_ceil(block) {
        file.write_all(&noise(block.min(len - i * block), seed + i as u64))
            .unwrap();
    }
}
