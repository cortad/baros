//! Which keys a bucket remote settles on, checked before any request leaves the machine. The
//! instance metadata service is pointed at a socket here that hangs up at once, so a test
//! can tell whether baros went to it.

mod common;

use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::thread;

use common::*;

const ASSUME_ROLE: &str = "[profile checkpoints-readonly]
role_arn = arn:aws:iam::123456789012:role/checkpoints-readonly
source_profile = default
";
const AWS_LOGIN: &str = "[default]
login_session = arn:aws:iam::123456789012:user/checkpoints
region = us-east-1
";
const LOGIN_UNREAD: &str = "the profile default uses login_session";
const LOGIN_WAY_OUT: &str = "aws configure export-credentials --profile default";
const SWITCH: &str = "and set AWS_PROFILE to that profile";
const UNREAD: &str = "the profile checkpoints-readonly uses role_arn";
const WAY_OUT: &str = "aws configure export-credentials --profile checkpoints-readonly";
const ROLE_HINT: &str = "or run on an EC2 instance with a role";
const MISSING: &str = "AWS_PROFILE is checkpoints-readonyl, but neither ~/.aws/config nor ~/.aws/credentials has that profile";

/// What `baros remote add` says when it fails with the AWS files `files` in a fresh home and
/// only the AWS variables `aws` set, and whether it went to the metadata service.
fn refusal(files: &[(&str, &str)], aws: &[(&str, &str)]) -> (String, bool) {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join(".aws")).unwrap();
    for (name, text) in files {
        fs::write(home.path().join(".aws").join(name), text).unwrap();
    }
    let project = home.path().join("project");
    fs::create_dir(&project).unwrap();
    ok(&project, &["init"]);
    let metadata = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", metadata.local_addr().unwrap());
    let (knock, knocked) = mpsc::channel();
    thread::spawn(move || {
        if let Ok(_connection) = metadata.accept() {
            let _ = knock.send(());
        }
    });
    let out = without_aws(&project, &["remote", "add", "origin", "s3://baros-keys"])
        .env("HOME", home.path())
        .env("AWS_REGION", "us-east-1")
        .env("AWS_EC2_METADATA_SERVICE_ENDPOINT", endpoint)
        .envs(aws.iter().copied())
        .output()
        .unwrap();
    assert!(!out.status.success(), "the remote was added");
    let asked = knocked.try_recv().is_ok();
    (String::from_utf8(out.stderr).unwrap(), asked)
}

fn without_aws(dir: &Path, args: &[&str]) -> Command {
    let mut run = command(dir, args);
    for (name, _) in std::env::vars().filter(|(name, _)| name.starts_with("AWS_")) {
        run.env_remove(name);
    }
    run
}

#[test]
fn an_assume_role_profile_is_refused_before_the_instance_role_is_tried() {
    let profile = [("AWS_PROFILE", "checkpoints-readonly")];
    let (said, asked) = refusal(&[("config", ASSUME_ROLE)], &profile);
    assert!(said.contains(UNREAD), "{said}");
    assert!(said.contains(WAY_OUT), "{said}");
    assert!(!asked);
}

#[test]
fn an_aws_login_profile_is_refused_before_the_instance_role_is_tried() {
    let (said, asked) = refusal(&[("config", AWS_LOGIN)], &[]);
    assert!(said.contains(LOGIN_UNREAD), "{said}");
    assert!(said.contains(LOGIN_WAY_OUT), "{said}");
    assert!(said.contains(SWITCH), "{said}");
    assert!(!asked);
}

#[test]
fn a_profile_neither_file_has_is_refused() {
    let profile = [("AWS_PROFILE", "checkpoints-readonyl")];
    let (said, asked) = refusal(&[("config", ASSUME_ROLE)], &profile);
    assert!(said.contains(MISSING), "{said}");
    assert!(!asked);
}

#[test]
fn the_machine_keys_go_only_to_aws() {
    let endpoint = [("AWS_ENDPOINT_URL_S3", "https://storage.example.com")];
    let (said, asked) = refusal(&[], &endpoint);
    assert!(said.contains("no S3 credentials"), "{said}");
    assert!(!said.contains("EC2"), "{said}");
    assert!(!asked);
}

#[test]
fn with_nothing_configured_the_instance_role_is_tried_last() {
    let (said, asked) = refusal(&[], &[]);
    assert!(said.contains(ROLE_HINT), "{said}");
    assert!(asked);
}
