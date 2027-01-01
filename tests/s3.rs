//! The S3 remote against a real S3 API. These tests run when `BAROS_TEST_BUCKET` names a bucket
//! that the AWS variables in the environment can write to; CI starts MinIO for them. Without it
//! they return at once, so a plain `cargo test` stays offline.

mod common;

use std::fs;
use std::io::{self, Read};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use common::*;

/// A location no other test uses, or `None` when no bucket is configured.
fn location(test: &str) -> Option<String> {
    let Ok(bucket) = std::env::var("BAROS_TEST_BUCKET") else {
        eprintln!("skipped: BAROS_TEST_BUCKET is not set");
        return None;
    };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    Some(format!(
        "s3://{bucket}/{test}-{}-{nanos}",
        std::process::id()
    ))
}

fn seeded(url: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let ana = dir.path().join("ana");
    fs::create_dir(&ana).unwrap();
    ok(&ana, &["init"]);
    fs::write(ana.join("weights.bin"), noise(6 << 20, 5)).unwrap();
    ok(&ana, &["add", "."]);
    ok(&ana, &["commit", "-m", "Baseline"]);
    ok(&ana, &["remote", "add", "origin", url]);
    ok(&ana, &["push"]);
    (dir, ana)
}

fn sent_objects(said: &str) -> usize {
    push_counts(said).0
}

#[test]
fn a_new_checkpoint_sends_only_what_changed() {
    let Some(url) = location("checkpoint") else {
        return;
    };
    let (dir, ana) = seeded(&url);
    let mut weights = fs::read(ana.join("weights.bin")).unwrap();
    weights[3 << 20..(3 << 20) + 4096].fill(7);
    fs::write(ana.join("weights.bin"), &weights).unwrap();
    ok(&ana, &["add", "."]);
    ok(&ana, &["commit", "-m", "Step 2000"]);
    let sent = sent_objects(&said(&ana, &["push"]));
    assert!(sent <= 6, "sent {sent} objects for a 4 KiB change");
    assert_eq!(sent_objects(&said(&ana, &["push"])), 0);

    ok(dir.path(), &["clone", &url, "bo"]);
    assert_eq!(
        fs::read(dir.path().join("bo/weights.bin")).unwrap(),
        weights
    );
}

#[test]
fn a_push_run_again_skips_the_chunks_it_stored() {
    let Some(url) = location("resume") else {
        return;
    };
    let (dir, ana) = seeded(&url);
    ok(dir.path(), &["clone", &url, "bo"]);
    let said = push_again_after_refusal(&ana, &dir.path().join("bo"));
    let (sent, already) = push_counts(&said);
    assert!(sent <= 3, "sent {sent} objects again");
    assert!(already >= 4, "found only {already} objects in the bucket");
}

/// Each agent commits a result and pushes until the push goes through, pulling after every
/// refusal. Every result must end up on the remote's main.
fn race(dir: &Path, url: &str, agents: usize, run: impl Fn(&Path, &[&str]) -> Output + Sync) {
    let succeeds = |path: &Path, args: &[&str]| {
        let out = run(path, args);
        assert!(
            out.status.success(),
            "baros {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let paths: Vec<PathBuf> = (0..agents)
        .map(|i| {
            let name = format!("racer{i}");
            succeeds(dir, &["clone", url, &name]);
            let path = dir.join(&name);
            fs::write(path.join(format!("result{i}.txt")), format!("{i}\n")).unwrap();
            ok(&path, &["add", "."]);
            ok(&path, &["commit", "-m", &format!("Result {i}")]);
            path
        })
        .collect();
    let (run, succeeds) = (&run, &succeeds);
    thread::scope(|scope| {
        for path in paths.iter().map(PathBuf::as_path) {
            scope.spawn(move || {
                for _ in 0..30 {
                    if run(path, &["push"]).status.success() {
                        return;
                    }
                    succeeds(path, &["pull"]);
                }
                panic!("push never went through");
            });
        }
    });
    ok(dir, &["clone", url, "check"]);
    for i in 0..agents {
        assert_eq!(
            fs::read_to_string(dir.join(format!("check/result{i}.txt"))).unwrap(),
            format!("{i}\n")
        );
    }
}

#[test]
fn racing_pushes_to_one_branch_lose_no_commit() {
    let Some(url) = location("race") else {
        return;
    };
    let (dir, _ana) = seeded(&url);
    race(dir.path(), &url, 6, baros);
}

/// Relays connections to the bucket and cuts every third one as soon as the bucket starts to
/// answer its first request, so that request takes effect and its reply is lost.
struct Relay {
    endpoint: String,
    cut: Arc<AtomicUsize>,
}

fn relay() -> Relay {
    let bucket = std::env::var("AWS_ENDPOINT_URL_S3").expect("AWS_ENDPOINT_URL_S3 is set");
    let target = bucket.trim_start_matches("http://").to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let cut = Arc::new(AtomicUsize::new(0));
    let counter = cut.clone();
    thread::spawn(move || {
        for (n, client) in listener.incoming().enumerate() {
            let client = client.unwrap();
            let server = TcpStream::connect(&target).unwrap();
            pipe(client.try_clone().unwrap(), server.try_clone().unwrap());
            if n % 3 == 2 {
                let counter = counter.clone();
                thread::spawn(move || {
                    let _ = (&server).read(&mut [0]);
                    counter.fetch_add(1, Ordering::Relaxed);
                    let _ = client.shutdown(Shutdown::Both);
                    let _ = server.shutdown(Shutdown::Both);
                });
            } else {
                pipe(server, client);
            }
        }
    });
    Relay { endpoint, cut }
}

fn pipe(mut from: TcpStream, mut to: TcpStream) {
    thread::spawn(move || {
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Write);
    });
}

#[test]
fn pushes_whose_replies_are_lost_lose_no_commit() {
    let Some(url) = location("lost-replies") else {
        return;
    };
    let (dir, _ana) = seeded(&url);
    let relay = relay();
    let through_relay = |path: &Path, args: &[&str]| {
        command(path, args)
            .env("AWS_ENDPOINT_URL_S3", &relay.endpoint)
            .output()
            .unwrap()
    };
    race(dir.path(), &url, 3, through_relay);
    assert!(relay.cut.load(Ordering::Relaxed) > 0);
}
