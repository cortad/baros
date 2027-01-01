//! Which keys a bucket remote settles on, checked before any request leaves the machine. The
//! instance metadata service, the container credentials endpoint and STS are pointed at
//! sockets here that never answer, so a test can tell whether baros went to any of them.

mod common;

use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

use common::*;

const ASSUME_ROLE: &str = "[profile checkpoints-readonly]
role_arn = arn:aws:iam::123456789012:role/checkpoints-readonly
source_profile = default
";
const UNREAD: &str = "the profile checkpoints-readonly uses role_arn";
const WAY_OUT: &str = "aws configure export-credentials --profile checkpoints-readonly";
const NONE: &str = "no S3 credentials";
const NOT_MACHINE: &str = "baros does not use an instance role or container credentials";
const MISSING: &str = "AWS_PROFILE is checkpoints-readonyl, but neither ~/.aws/config nor ~/.aws/credentials has that profile";
const POD_ROLE: &str = "arn:aws:iam::123456789012:role/checkpoints-pod";

/// What `baros remote add` says when it fails with the AWS files `files` in a fresh home and
/// only the AWS variables `aws` set, and whether it went to the metadata service, the
/// container credentials endpoint or STS. All three are configured unless `aws` changes them.
fn refusal(files: &[(&str, &str)], aws: &[(&str, &str)]) -> (String, bool) {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join(".aws")).unwrap();
    for (name, text) in files {
        fs::write(home.path().join(".aws").join(name), text).unwrap();
    }
    let project = home.path().join("project");
    fs::create_dir(&project).unwrap();
    ok(&project, &["init"]);
    let (instance, container, sts) = (listener(), listener(), listener());
    let container_url = format!("{}/v1/credentials", url(&container));
    let out = without_aws(&project, &["remote", "add", "origin", "s3://baros-keys"])
        .env("HOME", home.path())
        .env("AWS_REGION", "us-east-1")
        .env("AWS_EC2_METADATA_SERVICE_ENDPOINT", url(&instance))
        .env("AWS_CONTAINER_CREDENTIALS_FULL_URI", container_url)
        .env("AWS_CONTAINER_AUTHORIZATION_TOKEN", "container-token")
        .env("AWS_ENDPOINT_URL_STS", url(&sts))
        .envs(aws.iter().copied())
        .output()
        .unwrap();
    assert!(!out.status.success(), "the remote was added");
    let asked = [instance, container, sts]
        .iter()
        .any(|l| l.accept().is_ok());
    (String::from_utf8(out.stderr).unwrap(), asked)
}

/// A service account token where the EKS pod identity webhook would mount one.
fn pod_token() -> tempfile::NamedTempFile {
    let token = tempfile::NamedTempFile::new().unwrap();
    fs::write(token.path(), "eyJ.pod.token").unwrap();
    token
}

/// A socket that queues connections without answering them. It is read only after baros has
/// exited, and a connection stays queued after its client hangs up, so none can be missed.
fn listener() -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

fn url(listener: &TcpListener) -> String {
    format!("http://{}", listener.local_addr().unwrap())
}

fn without_aws(dir: &Path, args: &[&str]) -> Command {
    let mut run = command(dir, args);
    for (name, _) in std::env::vars().filter(|(name, _)| name.starts_with("AWS_")) {
        run.env_remove(name);
    }
    run
}

#[test]
fn an_assume_role_profile_is_refused() {
    let profile = [("AWS_PROFILE", "checkpoints-readonly")];
    let (said, asked) = refusal(&[("config", ASSUME_ROLE)], &profile);
    assert!(said.contains(UNREAD), "{said}");
    assert!(said.contains(WAY_OUT), "{said}");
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
fn an_aws_bucket_never_gets_container_credentials() {
    let (said, asked) = refusal(&[], &[]);
    assert!(said.contains(NONE), "{said}");
    assert!(said.contains(NOT_MACHINE), "{said}");
    assert!(!said.contains("EC2"), "{said}");
    assert!(!asked);
}

#[test]
fn an_aws_bucket_never_gets_the_instance_role() {
    let no_container = [("AWS_CONTAINER_CREDENTIALS_FULL_URI", "")];
    let (said, asked) = refusal(&[], &no_container);
    assert!(said.contains(NONE), "{said}");
    assert!(said.contains(NOT_MACHINE), "{said}");
    assert!(!said.contains("EC2"), "{said}");
    assert!(!asked);
}

#[test]
fn an_aws_bucket_names_the_web_identity_role_it_signs_as() {
    let token = pod_token();
    let closed = url(&TcpListener::bind("127.0.0.1:0").unwrap());
    let pod = [
        (
            "AWS_WEB_IDENTITY_TOKEN_FILE",
            token.path().to_str().unwrap(),
        ),
        ("AWS_ROLE_ARN", POD_ROLE),
        ("AWS_ENDPOINT_URL_STS", closed.as_str()),
    ];
    let (said, asked) = refusal(&[], &pod);
    let notice = format!("signing S3 requests as the role {POD_ROLE:?} from AWS_ROLE_ARN");
    assert!(said.contains(&notice), "{said}");
    assert!(said.contains("cannot reach STS"), "{said}");
    assert!(!asked);
}

#[test]
fn another_store_never_gets_the_web_identity_role() {
    let token = pod_token();
    let pod = [
        (
            "AWS_WEB_IDENTITY_TOKEN_FILE",
            token.path().to_str().unwrap(),
        ),
        ("AWS_ROLE_ARN", POD_ROLE),
        ("AWS_ENDPOINT_URL_S3", "https://storage.example.com"),
    ];
    let (said, asked) = refusal(&[], &pod);
    assert!(said.contains(NONE), "{said}");
    assert!(
        said.contains("AWS_WEB_IDENTITY_TOKEN_FILE only for buckets on AWS"),
        "{said}"
    );
    assert!(!said.contains(POD_ROLE), "{said}");
    assert!(!asked);
}

#[test]
fn another_store_never_gets_the_machine_keys() {
    let endpoint = [("AWS_ENDPOINT_URL_S3", "https://storage.example.com")];
    let (said, asked) = refusal(&[], &endpoint);
    assert!(said.contains(NONE), "{said}");
    assert!(!said.contains("EC2"), "{said}");
    assert!(!asked);
}

#[test]
fn a_profile_without_keys_never_gets_the_machine_keys() {
    let (said, asked) = refusal(&[("config", "[default]\nregion = us-east-1\n")], &[]);
    assert!(said.contains(NONE), "{said}");
    assert!(!asked);
}
