use std::io::Read;
use std::process::{ChildStdout, Command, Stdio};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::Credentials;

const FIELDS: [&str; 4] = [
    "AccessKeyId",
    "SecretAccessKey",
    "SessionToken",
    "Expiration",
];

/// The most a process may print, as for the HTTP sources. Keys take a few KiB at most.
const MOST: u64 = 1 << 20;

/// Runs the profile's `credential_process` through the shell, as the AWS SDKs do on Unix, and
/// reads the keys it prints. Its stdin and stderr stay on the terminal, so a process that asks
/// for a second factor can ask.
pub(super) fn run(command: &str) -> Result<Credentials> {
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("cannot start the profile's credential_process")?;
    let stdout = printed(child.stdout.take());
    if stdout.is_err() {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .context("cannot wait for the profile's credential_process")?;
    let stdout = stdout?;
    if !status.success() {
        bail!("the profile's credential_process failed ({status})");
    }
    let value: Value = serde_json::from_slice(&stdout)
        .context("the profile's credential_process printed something other than JSON")?;
    if value.get("Version").and_then(Value::as_u64) != Some(1) {
        bail!("the profile's credential_process printed a version other than 1");
    }
    Credentials::from_json(&value, FIELDS, "the profile's credential_process")
}

fn printed(pipe: Option<ChildStdout>) -> Result<Vec<u8>> {
    let pipe = pipe.context("the profile's credential_process has no output")?;
    let mut bytes = Vec::new();
    let read = pipe.take(MOST + 1).read_to_end(&mut bytes);
    read.context("cannot read what the profile's credential_process printed")?;
    if bytes.len() as u64 > MOST {
        bail!("the profile's credential_process printed more than 1 MiB");
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printing(json: &str) -> Result<Credentials> {
        run(&format!("echo '{json}'"))
    }

    #[test]
    fn reads_what_the_process_prints() {
        let json = r#"{"Version": 1, "AccessKeyId": "AKIDEXAMPLE", "SecretAccessKey": "s3cr3t", "SessionToken": "t0ken", "Expiration": "2100-01-01T00:00:00Z"}"#;
        let keys = printing(json).unwrap();
        assert_eq!(keys.access, "AKIDEXAMPLE");
        assert_eq!(keys.secret, "s3cr3t");
        assert_eq!(keys.token.as_deref(), Some("t0ken"));
        assert_eq!(keys.expires, Some(4_102_444_800));
        let json = r#"{"Version": 1, "AccessKeyId": "A", "SecretAccessKey": "S"}"#;
        assert_eq!(printing(json).unwrap().expires, None);
    }

    #[test]
    fn refuses_a_process_that_fails_or_prints_nonsense() {
        assert!(run("exit 3").is_err());
        assert!(run("echo not json").is_err());
        let json = r#"{"Version": 2, "AccessKeyId": "A", "SecretAccessKey": "S"}"#;
        assert!(printing(json).is_err());
        assert!(printing(r#"{"Version": 1, "AccessKeyId": "A"}"#).is_err());
    }

    #[test]
    fn stops_a_process_that_prints_without_end() {
        assert!(run("yes").is_err());
    }
}
