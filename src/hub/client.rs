//! Requests to the Hub and to the storage it hands uploads to. The access token goes only to the
//! Hub's own endpoint, never to an upload URL elsewhere, and no request follows a redirect.

use std::io::Read;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use ureq::http::Response;
use ureq::{Agent, AsSendBody, Body, SendBody};

use super::target::{RepoId, revision_segment};
use super::wire::{self, Action, Link, Mode, usable};

/// The largest answer baros reads from the Hub.
const MAX_ANSWER: u64 = 16 << 20;
/// How many files one preupload request asks about, and objects one batch request names.
const PREUPLOAD_BATCH: usize = 256;
const LFS_BATCH: usize = 100;
/// Every request may take this long, and an upload a further second per MiB it sends.
const BASE_TIMEOUT: Duration = Duration::from_secs(300);

const JSON: [(&str, &str); 1] = [("content-type", "application/json")];
const LFS: [(&str, &str); 2] = [
    ("accept", "application/vnd.git-lfs+json"),
    ("content-type", "application/vnd.git-lfs+json"),
];

/// The access token. It is never formatted: errors and output name only `HF_TOKEN`.
struct Token(String);

pub struct Hub {
    agent: Agent,
    /// The scheme and authority, as `https://huggingface.co`.
    endpoint: String,
    token: Token,
    repo: RepoId,
    revision: String,
}

impl Hub {
    /// Connects to `HF_ENDPOINT`, or huggingface.co when it is not set, with `HF_TOKEN`.
    pub fn open(repo: RepoId, revision: &str) -> Result<Hub> {
        let endpoint = std::env::var("HF_ENDPOINT")
            .ok()
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| "https://huggingface.co".to_owned());
        let endpoint = endpoint.trim_end_matches('/').to_owned();
        let bare = endpoint
            .split_once("://")
            .is_some_and(|(_, rest)| !rest.contains(['/', '?', '#']));
        if !bare || !usable(&endpoint) {
            bail!(
                "HF_ENDPOINT must be a scheme and host, such as https://huggingface.co, and plain http only on this machine"
            );
        }
        let token = std::env::var("HF_TOKEN").unwrap_or_default();
        if token.is_empty() {
            bail!("set HF_TOKEN to a Hub access token that can write to {repo}");
        }
        if !token.bytes().all(|b| b.is_ascii_graphic()) {
            bail!("HF_TOKEN holds characters no access token has");
        }
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(30)))
            .max_redirects(0)
            .build()
            .new_agent();
        Ok(Hub {
            agent,
            endpoint,
            token: Token(token),
            repo,
            revision: revision.to_owned(),
        })
    }

    /// `text` with every copy of the token taken out, for errors that may quote an answer.
    pub fn scrub(&self, text: &str) -> String {
        text.replace(&self.token.0, "[HF_TOKEN]")
    }

    fn api(&self, action: &str) -> String {
        format!(
            "{}/api/models/{}/{action}/{}",
            self.endpoint,
            self.repo,
            revision_segment(&self.revision)
        )
    }

    /// Asks how each file should travel. `files` holds each path, size and first bytes.
    pub fn upload_modes(&self, files: &[(&str, u64, &[u8])]) -> Result<Vec<Mode>> {
        let mut modes = Vec::with_capacity(files.len());
        for batch in files.chunks(PREUPLOAD_BATCH) {
            let asked: Vec<Value> = batch
                .iter()
                .map(|(path, size, sample)| {
                    json!({"path": path, "size": size, "sample": wire::base64(sample)})
                })
                .collect();
            let body = serde_json::to_vec(&json!({ "files": asked }))?;
            let answer = self.call("POST", &self.api("preupload"), &JSON, &body, 0)?;
            let paths: Vec<&str> = batch.iter().map(|(path, _, _)| *path).collect();
            modes.extend(wire::upload_modes(&answer, &paths)?);
        }
        Ok(modes)
    }

    /// Asks where to upload each LFS object, named by SHA-256 and size.
    pub fn lfs_batch(&self, objects: &[(String, u64)]) -> Result<Vec<Action>> {
        let url = format!("{}/{}.git/info/lfs/objects/batch", self.endpoint, self.repo);
        let mut actions = Vec::with_capacity(objects.len());
        for batch in objects.chunks(LFS_BATCH) {
            let named: Vec<Value> = batch
                .iter()
                .map(|(oid, size)| json!({"oid": oid, "size": size}))
                .collect();
            let body = serde_json::to_vec(&json!({
                "operation": "upload",
                "transfers": ["basic", "multipart"],
                "objects": named,
                "hash_algo": "sha256",
                "ref": {"name": self.revision},
            }))?;
            let answer = self.call("POST", &url, &LFS, &body, 0)?;
            actions.extend(wire::batch(&answer, batch)?);
        }
        Ok(actions)
    }

    /// Sends `size` bytes from `content` to `link` in one request.
    pub fn put(&self, link: &Link, content: impl Read, size: u64) -> Result<()> {
        let headers: Vec<(&str, &str)> = link
            .header
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.stream(&link.href, &headers, content, size)?;
        Ok(())
    }

    /// Sends `content` in parts of `chunk` bytes, one to each of `parts`, then tells `complete`
    /// which parts make the object.
    pub fn put_parts(
        &self,
        oid: &str,
        mut content: impl Read,
        size: u64,
        chunk: u64,
        parts: &[String],
        complete: &str,
    ) -> Result<()> {
        let mut sent = Vec::with_capacity(parts.len());
        for (i, url) in parts.iter().enumerate() {
            let len = chunk.min(size - chunk * i as u64);
            let response = self.stream(url, &[], (&mut content).take(len), len)?;
            let etag = response
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .filter(|v| !v.is_empty())
                .with_context(|| {
                    format!(
                        "the storage did not confirm part {} of {}",
                        i + 1,
                        &oid[..12]
                    )
                })?;
            sent.push(json!({"partNumber": i + 1, "etag": etag}));
        }
        let body = serde_json::to_vec(&json!({"oid": oid, "parts": sent}))?;
        self.call("POST", complete, &LFS, &body, 0)?;
        Ok(())
    }

    /// Asks the Hub to check an object it received.
    pub fn verify(&self, link: &Link, oid: &str, size: u64) -> Result<()> {
        let mut headers = LFS.to_vec();
        headers.extend(link.header.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        let body = serde_json::to_vec(&json!({"oid": oid, "size": size}))?;
        self.call("POST", &link.href, &headers, &body, 0)?;
        Ok(())
    }

    /// Makes the commit `ndjson` describes and returns its id when the Hub gives one.
    pub fn commit(&self, ndjson: &[u8]) -> Result<Option<String>> {
        let answer = self.call(
            "POST",
            &self.api("commit"),
            &[("content-type", "application/x-ndjson")],
            ndjson,
            ndjson.len() as u64,
        )?;
        Ok(wire::commit_oid(&answer))
    }

    /// A request with a body held in memory, whose answer is read whole.
    fn call(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        size: u64,
    ) -> Result<Vec<u8>> {
        let mut response = self.send(method, url, headers, body, size)?;
        response
            .body_mut()
            .with_config()
            .limit(MAX_ANSWER)
            .read_to_vec()
            .context("cannot read the Hub's answer")
    }

    fn stream(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        mut content: impl Read,
        size: u64,
    ) -> Result<Response<Body>> {
        let length = size.to_string();
        let mut all = headers.to_vec();
        all.push(("content-length", &length));
        self.send("PUT", url, &all, SendBody::from_reader(&mut content), size)
    }

    /// Sends one request, with the token when it goes to the Hub's endpoint, and fails unless
    /// the answer is a success.
    fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: impl AsSendBody,
        size: u64,
    ) -> Result<Response<Body>> {
        if !usable(url) {
            bail!("baros does not send to a URL the Hub gave: it must use https");
        }
        let authorization = format!("Bearer {}", self.token.0);
        let to_hub = url.starts_with(&format!("{}/", self.endpoint))
            && !headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        let timeout = BASE_TIMEOUT + Duration::from_secs(size >> 20);
        let request = match method {
            "POST" => self.agent.post(url),
            "PUT" => self.agent.put(url),
            _ => bail!("unsupported method {method}"),
        };
        let mut request = headers
            .iter()
            .fold(request, |r, (k, v)| r.header(*k, *v))
            .config()
            .timeout_global(Some(timeout))
            .build();
        if to_hub {
            request = request.header("authorization", &authorization);
        }
        let host = url.split('/').nth(2).unwrap_or_default();
        let mut response = request
            .send(body)
            .with_context(|| format!("cannot reach {host}"))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let answer = response
            .body_mut()
            .with_config()
            .limit(1 << 20)
            .read_to_vec()
            .unwrap_or_default();
        let said = wire::error_text(&answer);
        let what = match status.as_u16() {
            401 => "the Hub did not accept HF_TOKEN".to_owned(),
            403 => format!("HF_TOKEN may not write to {}", self.repo),
            404 if to_hub => format!(
                "the Hub has no model repository {} with a branch {} that HF_TOKEN can see; create them first",
                self.repo, self.revision
            ),
            300..=399 => format!("{host} answered with a redirect, which baros does not follow"),
            _ => format!("{host} answered {status}"),
        };
        if said.is_empty() {
            bail!("{what}");
        }
        bail!("{what}: {said}")
    }
}
