//! A run record: what ran, on which files, how it ended and what it reported.

use std::fmt::Write;

use anyhow::{Context, Result, bail};

use super::{
    FileRef, Signature, canonical, check_metric_name, check_run_id, check_text, parse_file_ref,
    parse_id, split_message,
};
use crate::id::Id;
use crate::repo::check_ref_name;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Exited(i32),
    Signaled(i32),
}

impl Outcome {
    pub fn succeeded(self) -> bool {
        self == Outcome::Exited(0)
    }
}

/// One execution of a command against a version: what ran, where, for how long, how it ended,
/// the numbers it reported and the files it left behind.
#[derive(Clone, PartialEq, Debug)]
pub struct Run {
    pub id: String,
    /// The commit that was checked out when the run started.
    pub version: Option<Id>,
    /// The branch that was checked out when the run started; none when HEAD was detached, or
    /// for a run recorded before runs kept their branch.
    pub branch: Option<String>,
    /// The tracked files exactly as they were when the run started, edits included.
    pub snapshot: Id,
    /// A commit of the files the run was asked to keep.
    pub output: Option<Id>,
    pub author: Signature,
    pub host: String,
    /// Milliseconds since the Unix epoch.
    pub started: i64,
    pub ended: i64,
    pub outcome: Outcome,
    pub command: Vec<String>,
    pub params: Vec<(String, String)>,
    /// The last value reported for each metric, in the order metrics first appeared.
    pub metrics: Vec<(String, f64)>,
    /// Every value reported, as `step<TAB>name<TAB>value` lines.
    pub series: Option<FileRef>,
    pub message: String,
}

impl Run {
    pub fn metric(&self, name: &str) -> Option<f64> {
        self.metrics
            .iter()
            .find(|(n, _)| n == name)
            .map(|&(_, v)| v)
    }

    pub fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = format!("run\nid {}\n", self.id);
        if let Some(version) = self.version {
            writeln!(out, "version {version}").unwrap();
        }
        if let Some(branch) = &self.branch {
            writeln!(out, "branch {branch}").unwrap();
        }
        writeln!(out, "snapshot {}", self.snapshot).unwrap();
        if let Some(output) = self.output {
            writeln!(out, "output {output}").unwrap();
        }
        writeln!(out, "author {}", self.author.encode()).unwrap();
        writeln!(out, "host {}", self.host).unwrap();
        writeln!(out, "started {}\nended {}", self.started, self.ended).unwrap();
        match self.outcome {
            Outcome::Exited(code) => writeln!(out, "exit {code}").unwrap(),
            Outcome::Signaled(signal) => writeln!(out, "signal {signal}").unwrap(),
        }
        writeln!(
            out,
            "command {}",
            serde_json::to_string(&self.command).unwrap()
        )
        .unwrap();
        for (key, value) in &self.params {
            writeln!(out, "param {key} {value}").unwrap();
        }
        for (name, value) in &self.metrics {
            writeln!(out, "metric {name} {value}").unwrap();
        }
        if let Some(s) = &self.series {
            writeln!(out, "series {} {} {}", s.kind.as_str(), s.id, s.size).unwrap();
        }
        writeln!(out, "\n{}", self.message).unwrap();
        out.into_bytes()
    }

    pub fn decode(bytes: &[u8]) -> Result<Run> {
        let (headers, message) = split_message(bytes, "run")?;
        let (mut id, mut snapshot, mut author, mut outcome) = (None, None, None, None);
        let (mut version, mut branch, mut output, mut series) = (None, None, None, None);
        let (mut host, mut started, mut ended, mut command) = (String::new(), 0, 0, Vec::new());
        let (mut params, mut metrics) = (Vec::new(), Vec::new());
        for (key, value) in headers {
            match key {
                "id" => {
                    check_run_id(value)?;
                    id = Some(value.to_owned());
                }
                "version" => version = Some(parse_id(value)?),
                "branch" => {
                    check_ref_name(value)?;
                    branch = Some(value.to_owned());
                }
                "snapshot" => snapshot = Some(parse_id(value)?),
                "output" => output = Some(parse_id(value)?),
                "author" => author = Some(Signature::decode(value)?),
                "host" => {
                    check_text(value, false)?;
                    host = value.to_owned();
                }
                "started" => started = value.parse()?,
                "ended" => ended = value.parse()?,
                "exit" => outcome = Some(Outcome::Exited(value.parse()?)),
                "signal" => outcome = Some(Outcome::Signaled(value.parse()?)),
                "command" => {
                    command = serde_json::from_str(value).context("malformed run command")?
                }
                "param" => {
                    let (k, v) = value.split_once(' ').unwrap_or((value, ""));
                    check_metric_name(k)?;
                    check_text(v, false)?;
                    params.push((k.to_owned(), v.to_owned()));
                }
                "metric" => {
                    let (name, v) = value.split_once(' ').context("malformed metric")?;
                    check_metric_name(name)?;
                    metrics.push((name.to_owned(), v.parse()?));
                }
                "series" => series = Some(parse_file_ref(value)?),
                _ => bail!("unknown run field {key:?}"),
            }
        }
        check_text(&message, true)?;
        let run = Run {
            id: id.context("run has no id")?,
            version,
            branch,
            snapshot: snapshot.context("run has no snapshot")?,
            output,
            author: author.context("run has no author")?,
            host,
            started,
            ended,
            outcome: outcome.context("run has no outcome")?,
            command,
            params,
            metrics,
            series,
            message,
        };
        canonical(bytes, run, Run::encode, "run")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::Kind;
    use crate::object::tests::signature;

    #[test]
    fn run_round_trip() {
        let run = Run {
            id: "k3x9p2mq".into(),
            version: Some(Id::of(b"v")),
            branch: Some("ana/lr-sweep".into()),
            snapshot: Id::of(b"s"),
            output: None,
            author: signature(),
            host: "gpu-7".into(),
            started: 1_767_225_600_000,
            ended: 1_767_229_200_000,
            outcome: Outcome::Signaled(15),
            command: vec![
                "python".into(),
                "train.py".into(),
                "--note".into(),
                "two words".into(),
            ],
            params: vec![("lr".into(), "3e-4".into())],
            metrics: vec![("loss".into(), 0.371), ("eval/acc".into(), f64::NAN)],
            series: Some(FileRef {
                kind: Kind::Blob,
                id: Id::of(b"series"),
                size: 42,
            }),
            message: "Does a longer warmup remove the early spikes?".into(),
        };
        let decoded = Run::decode(&run.encode()).unwrap();
        assert_eq!(decoded.metric("loss"), Some(0.371));
        assert!(decoded.metric("eval/acc").unwrap().is_nan());
        assert_eq!(decoded.command, run.command);
        assert_eq!(decoded.outcome, run.outcome);
        assert_eq!(decoded.param("lr"), Some("3e-4"));
        assert_eq!(decoded.branch.as_deref(), Some("ana/lr-sweep"));
        let mut bad = run.clone();
        bad.branch = Some("../x".into());
        assert!(Run::decode(&bad.encode()).is_err());
    }
}
