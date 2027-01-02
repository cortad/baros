//! Runs `helper.py` with the `python3` on PATH and reads its reply. The reply comes from a
//! process that imports third-party code, so it is checked like anything from a remote.

use std::io::{ErrorKind, Read};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::object::check_tracker_name;
use crate::output::clean;
use crate::redact::redact;

const SCRIPT: &str = include_str!("helper.py");

/// The most a reply may take; one is a short JSON object.
const REPLY_LIMIT: u64 = 64 << 10;

#[derive(Debug, PartialEq)]
pub enum Reply {
    /// MLflow opened a run, in the experiment with this id, on the server `tracking_uri` names.
    Started {
        run: String,
        experiment: String,
        tracking_uri: String,
    },
    /// How many values reached the tracker.
    Exported(u64),
    /// The tracker's client is not installed.
    Missing,
    /// What the client raised, with credentials masked.
    Failed(String),
}

impl Reply {
    pub fn parse(bytes: &[u8]) -> Result<Reply> {
        let value: Value = serde_json::from_slice(bytes).context("malformed reply")?;
        let object = value.as_object().context("malformed reply")?;
        let mut fields = object.iter();
        let (Some((key, value)), None) = (fields.next(), fields.next()) else {
            bail!("malformed reply");
        };
        Ok(match (key.as_str(), value) {
            ("exported", value) => Reply::Exported(value.as_u64().context("malformed reply")?),
            ("missing", Value::String(_)) => Reply::Missing,
            ("failed", Value::String(why)) => Reply::Failed(mask(why)),
            ("started", Value::Object(run)) => {
                let field = |name: &str| -> Result<String> {
                    let value = run
                        .get(name)
                        .and_then(Value::as_str)
                        .with_context(|| format!("the reply has no {name}"))?;
                    Ok(value.to_owned())
                };
                let (id, experiment) = (field("run")?, field("experiment")?);
                check_tracker_name(&id)?;
                check_tracker_name(&experiment)?;
                Reply::Started {
                    run: id,
                    experiment,
                    tracking_uri: field("tracking_uri")?,
                }
            }
            _ => bail!("malformed reply"),
        })
    }
}

/// Runs `action` with `args` and returns the helper's reply. The helper reads nothing from
/// stdin, so no client can stop to ask for a login.
pub fn call(action: &str, args: &[&str]) -> Result<Reply> {
    let spawned = Command::new("python3")
        .args(["-I", "-c", SCRIPT, action])
        .args(args)
        .env("WANDB_SILENT", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Err(e) if e.kind() == ErrorKind::NotFound => bail!("there is no python3 on PATH"),
        spawned => spawned.context("cannot start python3")?,
    };
    let mut out = Vec::new();
    let read = child
        .stdout
        .take()
        .context("python3 has no stdout")?
        .take(REPLY_LIMIT)
        .read_to_end(&mut out);
    let status = child.wait()?;
    read?;
    Reply::parse(&out).with_context(|| format!("python3 ended ({status}) without a reply"))
}

/// An error a client raised, as baros prints it: credentials masked as in a run's command line,
/// no control characters, and at most 500 characters.
fn mask(why: &str) -> String {
    let masked = redact(&[why.to_owned()], Vec::new()).command.concat();
    clean(&masked).chars().take(500).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_read_and_checked() {
        assert_eq!(
            Reply::parse(b"{\"exported\": 12}\n").unwrap(),
            Reply::Exported(12)
        );
        assert_eq!(
            Reply::parse(b"{\"missing\": \"wandb\"}").unwrap(),
            Reply::Missing
        );
        let started = br#"{"started": {"run": "0f3c", "experiment": "7", "tracking_uri": "http://127.0.0.1:5000"}}"#;
        assert_eq!(
            Reply::parse(started).unwrap(),
            Reply::Started {
                run: "0f3c".into(),
                experiment: "7".into(),
                tracking_uri: "http://127.0.0.1:5000".into()
            }
        );
        for bad in [
            &b""[..],
            b"[]",
            b"{}",
            b"{\"exported\": -1}",
            b"{\"exported\": 1, \"missing\": \"wandb\"}",
            br#"{"started": {"run": "../x", "experiment": "7", "tracking_uri": ""}}"#,
            br#"{"started": {"run": "0f3c", "experiment": "7"}}"#,
        ] {
            assert!(
                Reply::parse(bad).is_err(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn a_failure_is_shown_without_its_credentials() {
        let failed = br#"{"failed": "MlflowException: POST https://ana:hunter2@mlflow.example.com/api failed\u001b[2J with token hf_abcdefghijklmnopqrstuvwxyz0123456789"}"#;
        let Reply::Failed(why) = Reply::parse(failed).unwrap() else {
            panic!("not a failure");
        };
        assert!(
            why.starts_with("MlflowException: POST https://***@mlflow.example.com/api failed"),
            "{why}"
        );
        assert!(
            !why.contains("hunter2") && !why.contains("hf_abcdefghij") && !why.contains('\u{1b}'),
            "{why}"
        );
    }
}
