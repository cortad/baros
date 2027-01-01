use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::Credentials;

const FIELDS: [&str; 4] = [
    "AccessKeyId",
    "SecretAccessKey",
    "SessionToken",
    "Expiration",
];

/// Runs the profile's `credential_process` through the shell, as the AWS SDKs do on Unix, and
/// reads the keys it prints. Its stdin and stderr stay on the terminal, so a process that asks
/// for a second factor can ask.
pub(super) fn run(command: &str) -> Result<Credentials> {
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::inherit())
        .stderr(Stdio::inherit())
        .output()
        .context("cannot start the profile's credential_process")?;
    if !output.status.success() {
        bail!(
            "the profile's credential_process failed ({})",
            output.status
        );
    }
    let value: Value = serde_json::from_slice(&output.stdout)
        .context("the profile's credential_process printed something other than JSON")?;
    if value.get("Version").and_then(Value::as_u64) != Some(1) {
        bail!("the profile's credential_process printed a version other than 1");
    }
    Credentials::from_json(&value, FIELDS, "the profile's credential_process")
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
}
