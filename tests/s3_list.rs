//! A bucket whose listing never ends: every page of refs says another one follows.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use common::*;

/// Serves a baros remote at `bucket/x` that answers every listing with 1,000 run refs and a
/// fresh continuation token, for as long as it is asked.
fn endless_bucket() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut header = String::new();
            while reader.read_line(&mut header).unwrap() > 2 {
                header.clear();
            }
            let body = if request.contains("list-type=2") {
                let keys: String = (0..1000)
                    .map(|i| format!("<Key>x/refs/runs/r{n}x{i}</Key>"))
                    .collect();
                format!(
                    "<ListBucketResult>{keys}<IsTruncated>true</IsTruncated>\
                     <NextContinuationToken>t{n}</NextContinuationToken></ListBucketResult>"
                )
            } else {
                "baros remote 1\n".to_owned()
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body.as_bytes());
        }
    });
    url
}

#[test]
fn a_listing_that_never_ends_fails_the_clone() {
    let home = tempfile::tempdir().unwrap();
    let mut clone = command(home.path(), &["clone", "s3://bucket/x", "c"]);
    for (name, _) in std::env::vars().filter(|(name, _)| name.starts_with("AWS_")) {
        clone.env_remove(name);
    }
    let mut child = clone
        .env("HOME", home.path())
        .env("AWS_ACCESS_KEY_ID", "AKIAEXAMPLE")
        .env("AWS_SECRET_ACCESS_KEY", "secret")
        .env("AWS_ENDPOINT_URL", endless_bucket())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(30) {
            child.kill().unwrap();
            panic!("the clone was still listing after 30 s");
        }
        thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success());
    assert!(said.contains("more than 64 MiB of key names"), "{said}");
    assert!(!home.path().join("c").exists());
}
