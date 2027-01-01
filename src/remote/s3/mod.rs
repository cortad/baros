mod config;
mod request;
mod retry;
mod sign;

use std::time::Duration;

use anyhow::{Context, Result, bail};
use ureq::Agent;

use super::Remote;
use crate::repo::now_ms;
use config::{Aws, Credentials, credentials, endpoint_host, env, profile_value};
use request::{Method, Reply, after};
use sign::encode;

/// Objects at least this large are looked up before they are sent. A lookup costs one round
/// trip, and a push run again after a failure then skips the chunks it stored the first time
/// instead of uploading them again.
const LOOK_FIRST: usize = 64 << 10;

/// A remote in an S3-compatible bucket: AWS S3, Cloudflare R2, MinIO and the rest that honour
/// conditional writes. Refs move with `If-Match` on the ETag the writer last read, new keys are
/// written with `If-None-Match: *`, so no server or database is needed between writers.
pub struct Bucket {
    agent: Agent,
    scheme: &'static str,
    host: String,
    /// The bucket's path: empty for virtual-hosted AWS endpoints, `/<bucket>` for path-style.
    base: String,
    /// Where the repository lives inside the bucket, ending in `/` unless it is the root.
    prefix: String,
    region: String,
    keys: Credentials,
}

impl Bucket {
    /// Opens `bucket/optional/prefix`. The endpoint, region and keys come from the environment
    /// variables the AWS tools read; the region can also come from the active profile in
    /// `~/.aws/config`, and the keys from its static keys in `~/.aws/credentials`.
    pub fn open(location: &str) -> Result<Bucket> {
        let (bucket, prefix) = location.split_once('/').unwrap_or((location, ""));
        let bucket_ok = (3..=63).contains(&bucket.len())
            && bucket
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.');
        if !bucket_ok {
            bail!("{bucket:?} is not a valid bucket name");
        }
        let prefix = prefix.trim_matches('/');
        if prefix.split('/').any(|p| p == ".." || p == ".") || prefix.contains(['\n', '?', '#']) {
            bail!("{prefix:?} is not a usable key prefix");
        }
        let prefix = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };
        let region = env("AWS_REGION")
            .or_else(|| env("AWS_DEFAULT_REGION"))
            .or_else(|| profile_value(Aws::Config, "region"))
            .unwrap_or_else(|| "us-east-1".to_owned());
        if !is_region(&region) {
            bail!("{region:?} is not an S3 region");
        }
        let (scheme, host, base) = match env("AWS_ENDPOINT_URL_S3")
            .or_else(|| env("AWS_ENDPOINT_URL"))
        {
            Some(endpoint) => {
                let (scheme, host) = endpoint_host(&endpoint)?;
                (scheme, host, format!("/{bucket}"))
            }
            None if bucket.contains('.') => bail!(
                "bucket names with dots need path-style requests; set AWS_ENDPOINT_URL_S3=https://s3.REGION.amazonaws.com with the bucket's region"
            ),
            None => (
                "https",
                format!("{bucket}.s3.{region}.amazonaws.com"),
                String::new(),
            ),
        };
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(30)))
            .max_redirects(0)
            .build()
            .new_agent();
        Ok(Bucket {
            agent,
            scheme,
            host,
            base,
            prefix,
            region,
            keys: credentials()?,
        })
    }

    /// Fails unless the bucket honours both conditional writes that refs move by: a second
    /// create with `If-None-Match: *` and an update with a stale `If-Match` must both be
    /// refused. A bucket that ignores either would let two writers move one ref and lose a commit.
    pub fn verify(&self) -> Result<()> {
        let probe = format!(".baros-probe-{}", now_ms());
        let created = self.put_if_absent(&probe, b"1")?;
        let recreated = self.put_if_absent(&probe, b"2")?;
        let etag = self
            .get_with_etag(&probe)?
            .map(|(_, etag)| etag)
            .unwrap_or_default();
        let stale = self.conditional_put(&probe, b"3", ("if-match", "\"0\""))?;
        let current = self.conditional_put(&probe, b"4", ("if-match", &etag))?;
        let deleted = self.request(Method::Delete, &self.url(Some(&probe), &[]), &[], b"")?;
        check(&deleted, "delete the probe")?;
        if !created || recreated || stale || !current {
            bail!("this bucket ignores conditional writes, so refs cannot move safely in it");
        }
        Ok(())
    }

    fn url(&self, key: Option<&str>, query: &[(&str, &str)]) -> Signed {
        let path = match key {
            Some(key) => format!(
                "{}/{}",
                self.base,
                encode(&format!("{}{key}", self.prefix), false)
            ),
            None => format!("{}/", self.base),
        };
        let mut pairs: Vec<(String, String)> = query
            .iter()
            .map(|(k, v)| (encode(k, true), encode(v, true)))
            .collect();
        pairs.sort();
        let query = pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        Signed { path, query }
    }

    fn get_with_etag(&self, key: &str) -> Result<Option<(Vec<u8>, String)>> {
        let reply = self.request(Method::Get, &self.url(Some(key), &[]), &[], b"")?;
        if reply.status == 404 {
            return Ok(None);
        }
        check(&reply, &format!("read {key}"))?;
        Ok(Some((reply.body, reply.etag)))
    }

    /// Writes `key` unless it exists. Returns whether this call created it.
    fn put_if_absent(&self, key: &str, bytes: &[u8]) -> Result<bool> {
        self.conditional_put(key, bytes, ("if-none-match", "*"))
    }

    /// Writes `key` under `condition` and returns whether this write took effect. When the
    /// bucket refuses a retry, the attempt before it may have landed with only its reply lost,
    /// so the key is read back: if it holds `bytes`, the write is this one.
    fn conditional_put(&self, key: &str, bytes: &[u8], condition: (&str, &str)) -> Result<bool> {
        let reply = self.request(Method::Put, &self.url(Some(key), &[]), &[condition], bytes)?;
        if reply.status != 412 {
            check(&reply, &format!("write {key}"))?;
            return Ok(true);
        }
        Ok(reply.attempts > 1 && self.get(key)?.as_deref() == Some(bytes))
    }
}

struct Signed {
    path: String,
    query: String,
}

impl Remote for Bucket {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.get_with_etag(key)?.map(|(bytes, _)| bytes))
    }

    fn put(&self, key: &str, bytes: &[u8]) -> Result<bool> {
        if bytes.len() >= LOOK_FIRST && self.exists(key)? {
            return Ok(false);
        }
        let absent = [("if-none-match", "*")];
        let reply = self.request(Method::Put, &self.url(Some(key), &[]), &absent, bytes)?;
        if reply.status == 412 {
            return Ok(reply.attempts > 1);
        }
        check(&reply, &format!("write {key}"))?;
        Ok(true)
    }

    fn exists(&self, key: &str) -> Result<bool> {
        let reply = self.request(Method::Head, &self.url(Some(key), &[]), &[], b"")?;
        if reply.status == 404 {
            return Ok(false);
        }
        check(&reply, &format!("look up {key}"))?;
        Ok(true)
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let full = format!("{}{prefix}", self.prefix);
        let mut keys = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut query = vec![("list-type", "2"), ("prefix", full.as_str())];
            if let Some(token) = &token {
                query.push(("continuation-token", token));
            }
            let reply = self.request(Method::Get, &self.url(None, &query), &[], b"")?;
            check(&reply, &format!("list {prefix}"))?;
            let xml = String::from_utf8(reply.body)
                .with_context(|| format!("the listing of {prefix} is not UTF-8"))?;
            keys.extend(
                tags(&xml, "Key").filter_map(|k| k.strip_prefix(&self.prefix).map(str::to_owned)),
            );
            token = tags(&xml, "NextContinuationToken").next();
            if tags(&xml, "IsTruncated").next().as_deref() != Some("true") || token.is_none() {
                return Ok(keys);
            }
        }
    }

    fn swap(&self, key: &str, old: Option<&[u8]>, new: &[u8]) -> Result<bool> {
        let Some(old) = old else {
            return self.put_if_absent(key, new);
        };
        match self.get_with_etag(key)? {
            Some((current, etag)) if current == old => {
                self.conditional_put(key, new, ("if-match", &etag))
            }
            _ => Ok(false),
        }
    }
}

/// Turns an error reply into an error that carries S3's own code and message.
fn check(reply: &Reply, doing: &str) -> Result<()> {
    let status = reply.status;
    if status.is_success() {
        return Ok(());
    }
    let body = String::from_utf8_lossy(&reply.body);
    let region = reply
        .region
        .clone()
        .or_else(|| tags(&body, "Region").next())
        .filter(|r| is_region(r));
    if let Some(region) = region.filter(|_| matches!(status.as_u16(), 301 | 400)) {
        bail!(
            "cannot {doing}: the bucket is in {region}; set AWS_REGION={region}, and the region in AWS_ENDPOINT_URL_S3 if you set one"
        );
    }
    let code = tags(&body, "Code").next().unwrap_or_default();
    let message = tags(&body, "Message").next().unwrap_or_default();
    let tries = after(reply.attempts);
    bail!("cannot {doing}{tries}: {status} {code} {message}")
}

fn is_region(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The text of every `<name>` element, with XML's escapes undone.
fn tags<'a>(xml: &'a str, name: &'a str) -> impl Iterator<Item = String> + 'a {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let mut rest = xml;
    std::iter::from_fn(move || {
        let start = rest.find(&open)? + open.len();
        let end = start + rest[start..].find(&close)?;
        let text = &rest[start..end];
        rest = &rest[end + close.len()..];
        Some(
            text.replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_list_responses() {
        let xml = "<ListBucketResult><Contents><Key>p/refs/heads/main</Key></Contents>\
                   <Contents><Key>p/refs/runs/k3x9&amp;</Key></Contents><IsTruncated>false</IsTruncated></ListBucketResult>";
        assert_eq!(
            tags(xml, "Key").collect::<Vec<_>>(),
            ["p/refs/heads/main", "p/refs/runs/k3x9&"]
        );
        assert_eq!(tags(xml, "IsTruncated").next().as_deref(), Some("false"));
    }
}
