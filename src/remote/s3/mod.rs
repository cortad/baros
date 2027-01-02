mod config;
mod keys;
mod sign;

use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ureq::http::Response;
use ureq::{Agent, Body};

use super::{Put, Remote};
use crate::object::MAX_OBJECT;
use crate::repo::now_ms;
use config::{Aws, endpoint_host, env, profile_value};
use keys::Keys;
use sign::encode;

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
    keys: Keys,
}

impl Bucket {
    /// Opens `bucket/optional/prefix`. The endpoint and region come from the environment
    /// variables the AWS tools read, and the region can also come from the active profile in
    /// `~/.aws/config`. The keys come from wherever the AWS tools would find them.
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
            .timeout_global(Some(Duration::from_secs(600)))
            .max_redirects(0)
            .build()
            .new_agent();
        let keys = Keys::load(&region, is_aws(&host))?;
        Ok(Bucket {
            agent,
            scheme,
            host,
            base,
            prefix,
            region,
            keys,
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
        let mut response = self.send("DELETE", &self.url(Some(&probe), &[]), &[], b"")?;
        check(&mut response, "delete the probe")?;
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
        let mut response = self.send("GET", &self.url(Some(key), &[]), &[], b"")?;
        if response.status().as_u16() == 404 {
            return Ok(None);
        }
        check(&mut response, &format!("read {key}"))?;
        let etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_OBJECT)
            .read_to_vec()
            .with_context(|| format!("cannot read {key}"))?;
        Ok(Some((bytes, etag)))
    }

    /// Whether `key` holds exactly `bytes`, with the ETag of what it holds, or `None` when it
    /// is gone. A copy of another length is never read, however large it is.
    fn compare(&self, key: &str, bytes: &[u8]) -> Result<Option<(bool, String)>> {
        let mut response = self.send("GET", &self.url(Some(key), &[]), &[], b"")?;
        if response.status().as_u16() == 404 {
            return Ok(None);
        }
        check(&mut response, &format!("read {key}"))?;
        let header = |name: &str| {
            let value = response.headers().get(name)?;
            value.to_str().ok().map(str::to_owned)
        };
        let etag = header("etag").unwrap_or_default();
        if header("content-length") != Some(bytes.len().to_string()) {
            return Ok(Some((false, etag)));
        }
        let there = response
            .body_mut()
            .with_config()
            .limit(bytes.len() as u64)
            .read_to_vec()
            .with_context(|| format!("cannot read {key}"))?;
        Ok(Some((there == bytes, etag)))
    }

    /// Writes `key` unless it exists. Returns whether this call created it.
    fn put_if_absent(&self, key: &str, bytes: &[u8]) -> Result<bool> {
        self.conditional_put(key, bytes, ("if-none-match", "*"))
    }

    fn conditional_put(&self, key: &str, bytes: &[u8], condition: (&str, &str)) -> Result<bool> {
        for attempt in 0.. {
            let mut response = self.send("PUT", &self.url(Some(key), &[]), &[condition], bytes)?;
            match response.status().as_u16() {
                412 => return Ok(false),
                409 if attempt < 4 => thread::sleep(Duration::from_millis(50 << attempt)),
                _ => {
                    check(&mut response, &format!("write {key}"))?;
                    return Ok(true);
                }
            }
        }
        unreachable!()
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

    fn put(&self, key: &str, bytes: &[u8]) -> Result<Put> {
        if self.put_if_absent(key, bytes)? {
            return Ok(Put::Created);
        }
        match self.compare(key, bytes)? {
            Some((true, _)) => Ok(Put::Present),
            Some((false, etag)) if self.conditional_put(key, bytes, ("if-match", &etag))? => {
                Ok(Put::Replaced)
            }
            _ => bail!("{key} changed on the remote while this push replaced it; push again"),
        }
    }

    fn delete(&self, key: &str) -> Result<()> {
        let mut response = self.send("DELETE", &self.url(Some(key), &[]), &[], b"")?;
        check(&mut response, &format!("delete {key}"))
    }

    fn exists(&self, key: &str) -> Result<bool> {
        let mut response = self.send("HEAD", &self.url(Some(key), &[]), &[], b"")?;
        if response.status().as_u16() == 404 {
            return Ok(false);
        }
        check(&mut response, &format!("look up {key}"))?;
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
            let mut response = self.send("GET", &self.url(None, &query), &[], b"")?;
            check(&mut response, &format!("list {prefix}"))?;
            let xml = response
                .body_mut()
                .with_config()
                .limit(64 << 20)
                .read_to_string()?;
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

/// Turns an error response into an error that carries S3's own code and message.
fn check(response: &mut Response<Body>, doing: &str) -> Result<()> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let header = response
        .headers()
        .get("x-amz-bucket-region")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = response
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_string()
        .unwrap_or_default();
    let region = header
        .or_else(|| tags(&body, "Region").next())
        .filter(|r| is_region(r));
    if let Some(region) = region.filter(|_| matches!(status.as_u16(), 301 | 400)) {
        bail!(
            "cannot {doing}: the bucket is in {region}; set AWS_REGION={region}, and the region in AWS_ENDPOINT_URL_S3 if you set one"
        );
    }
    let code = tags(&body, "Code").next().unwrap_or_default();
    let message = tags(&body, "Message").next().unwrap_or_default();
    bail!("cannot {doing}: {status} {code} {message}")
}

fn is_region(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether a bucket endpoint's authority belongs to AWS. A web identity's keys go to nobody
/// else: an R2 or MinIO user in a pod with a role should be told to set keys, and the session
/// token is credential material even without its secret.
fn is_aws(host: &str) -> bool {
    let name = host.split(':').next().unwrap_or_default();
    let name = name.to_ascii_lowercase();
    name.ends_with(".amazonaws.com") || name.ends_with(".amazonaws.com.cn")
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
    use std::sync::mpsc::Receiver;

    use super::*;
    use keys::test_server::serve;

    #[test]
    fn only_aws_endpoints_count_as_aws() {
        for host in [
            "checkpoints.s3.us-east-1.amazonaws.com",
            "s3.cn-north-1.amazonaws.com.cn",
            "S3.EU-WEST-1.AMAZONAWS.COM:443",
        ] {
            assert!(is_aws(host), "{host}");
        }
        for host in [
            "abc.r2.cloudflarestorage.com",
            "127.0.0.1:9000",
            "[::1]:9000",
            "s3.amazonaws.com.example.net",
            "notamazonaws.com",
        ] {
            assert!(!is_aws(host), "{host}");
        }
    }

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

    /// A path-style bucket `b` at a server that answers with `replies`, one per request.
    fn bucket(replies: Vec<(u16, String)>) -> (Bucket, Receiver<String>) {
        let served = serve(replies);
        let bucket = Bucket {
            agent: Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .new_agent(),
            scheme: "http",
            host: served.url.trim_start_matches("http://").to_owned(),
            base: "/b".into(),
            prefix: String::new(),
            region: "us-east-1".into(),
            keys: Keys::fixed(),
        };
        (bucket, served.requests)
    }

    fn put_line(request: &str) -> bool {
        request.starts_with("put /b/objects/ab/cd ")
    }

    #[test]
    fn put_replaces_an_object_that_holds_other_bytes() {
        let replies = vec![
            (412, String::new()),
            (200, "forged".into()),
            (200, String::new()),
        ];
        let (bucket, requests) = bucket(replies);
        assert_eq!(
            bucket.put("objects/ab/cd", b"honest").unwrap(),
            Put::Replaced
        );
        let requests: Vec<String> = requests.iter().collect();
        assert!(put_line(&requests[0]) && requests[0].contains("if-none-match: *"));
        assert!(requests[1].starts_with("get /b/objects/ab/cd "));
        assert!(put_line(&requests[2]) && requests[2].contains("if-match: "));
        assert!(requests[2].ends_with("\r\n\r\nhonest"));
    }

    #[test]
    fn put_replaces_a_copy_of_another_length() {
        let longer = "honest, with a tail".to_owned();
        let replies = vec![(412, String::new()), (200, longer), (200, String::new())];
        let (bucket, _) = bucket(replies);
        assert_eq!(
            bucket.put("objects/ab/cd", b"honest").unwrap(),
            Put::Replaced
        );
    }

    #[test]
    fn put_leaves_an_object_that_holds_the_same_bytes() {
        let (there, requests) = bucket(vec![(412, String::new()), (200, "honest".into())]);
        assert_eq!(there.put("objects/ab/cd", b"honest").unwrap(), Put::Present);
        assert_eq!(requests.iter().count(), 2);

        let (empty, requests) = bucket(vec![(201, String::new())]);
        assert_eq!(empty.put("objects/ab/cd", b"honest").unwrap(), Put::Created);
        assert_eq!(requests.iter().count(), 1);
    }
}
