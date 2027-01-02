//! How long an export of one large checkpoint takes against the stand-in, and the most memory
//! baros held while doing it. Not run by default:
//!
//! `cargo test --release --test hub -- --ignored --nocapture`, with `BAROS_HUB_MIB` for the
//! checkpoint's size in MiB (256 when unset).

use std::fs;
use std::process::{Child, Stdio};
use std::time::Instant;

use super::common::*;
use super::server::{REPO, StandIn, TOKEN};

#[test]
#[ignore]
fn measure_a_large_export() {
    let mib: usize = std::env::var("BAROS_HUB_MIB").map_or(256, |v| v.parse().unwrap());
    let r = repo();
    fs::write(r.root.join("model.safetensors"), noise(mib << 20, 11)).unwrap();
    ok(&r.root, &["add", "."]);
    ok(&r.root, &["commit", "-m", "Checkpoint"]);
    let hub = StandIn::start();
    let to = format!("hf://{REPO}");
    for round in ["first", "again"] {
        let started = Instant::now();
        let child = command(&r.root, &["export", "main", &to])
            .env("HF_ENDPOINT", &hub.endpoint)
            .env("HF_TOKEN", TOKEN)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (status, peak) = wait_with_peak_memory(child);
        assert_eq!(status, 0);
        println!(
            "{round}: {mib} MiB in {:.2} s, peak resident memory {} MiB",
            started.elapsed().as_secs_f64(),
            peak >> 20
        );
    }
}

/// Waits for a child process and returns its exit status and its peak resident set in bytes.
fn wait_with_peak_memory(child: Child) -> (i32, u64) {
    let pid = child.id();
    let mut status = 0;
    // SAFETY: rusage is plain data that wait4 fills in, and the pid is a child not yet waited for.
    let (waited, usage) = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        let waited = libc::wait4(pid as libc::pid_t, &mut status, 0, &mut usage);
        (waited, usage)
    };
    assert_eq!(waited, pid as libc::pid_t);
    let peak = usage.ru_maxrss as u64;
    let peak = if cfg!(target_os = "macos") {
        peak
    } else {
        peak << 10
    };
    (libc::WEXITSTATUS(status), peak)
}
