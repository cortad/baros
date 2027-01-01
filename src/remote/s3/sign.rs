use std::fmt::Write;

use anyhow::{Context, Result, bail};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use ureq::Body;
use ureq::http::Response;

use super::{Bucket, Signed};
use crate::output::civil_date;
use crate::repo::now_ms;

impl Bucket {
    /// Signs and sends one request with AWS Signature Version 4.
    pub(super) fn send(
        &self,
        method: &str,
        target: &Signed,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Response<Body>> {
        let now = now_ms() / 1000;
        let (y, mo, d) = civil_date(now.div_euclid(86_400));
        let secs = now.rem_euclid(86_400);
        let date = format!("{y:04}{mo:02}{d:02}");
        let stamp = format!(
            "{date}T{:02}{:02}{:02}Z",
            secs / 3600,
            secs / 60 % 60,
            secs % 60
        );
        let payload = hex(&Sha256::digest(body));
        let mut signed = vec![
            ("host", self.host.clone()),
            ("x-amz-content-sha256", payload.clone()),
            ("x-amz-date", stamp.clone()),
        ];
        let keys = self.keys.current()?;
        if let Some(token) = &keys.token {
            signed.push(("x-amz-security-token", token.clone()));
        }
        let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
        let names = signed.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");
        let canonical = format!(
            "{method}\n{}\n{}\n{canonical_headers}\n{names}\n{payload}",
            target.path, target.query
        );
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
            hex(&Sha256::digest(canonical.as_bytes()))
        );
        let key = [date.as_str(), self.region.as_str(), "s3", "aws4_request"]
            .iter()
            .fold(
                format!("AWS4{}", keys.secret).into_bytes(),
                |key, part| hmac(&key, part.as_bytes()),
            );
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={names}, Signature={}",
            keys.access,
            hex(&hmac(&key, to_sign.as_bytes()))
        );

        let mut url = format!("{}://{}{}", self.scheme, self.host, target.path);
        if !target.query.is_empty() {
            url.push('?');
            url.push_str(&target.query);
        }
        let mut all: Vec<(&str, &str)> = signed
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .filter(|(k, _)| *k != "host")
            .collect();
        all.push(("authorization", &authorization));
        all.extend_from_slice(headers);
        let result = match method {
            "GET" => all
                .iter()
                .fold(self.agent.get(&url), |r, (k, v)| r.header(*k, *v))
                .call(),
            "DELETE" => all
                .iter()
                .fold(self.agent.delete(&url), |r, (k, v)| r.header(*k, *v))
                .call(),
            "HEAD" => all
                .iter()
                .fold(self.agent.head(&url), |r, (k, v)| r.header(*k, *v))
                .call(),
            "PUT" => all
                .iter()
                .fold(self.agent.put(&url), |r, (k, v)| r.header(*k, *v))
                .send(body),
            _ => bail!("unsupported method {method}"),
        };
        result.with_context(|| format!("cannot reach {}", self.host))
    }
}

/// SigV4 URI encoding: every byte but `A-Za-z0-9-._~` as `%XX`, and `/` too in query values.
pub(super) fn encode(s: &str, slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || (b == b'/' && !slash) {
            out.push(b as char);
        } else {
            write!(out, "%{b:02X}").unwrap();
        }
    }
    out
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            write!(s, "{b:02x}").unwrap();
            s
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_key_matches_the_aws_example() {
        let key = ["20150830", "us-east-1", "iam", "aws4_request"]
            .iter()
            .fold(
                b"AWS4wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_vec(),
                |key, part| hmac(&key, part.as_bytes()),
            );
        assert_eq!(
            hex(&key),
            "c4afb1cc5771d871763a393e44b703571b55cc28424d1a5e86da6ed3c154a4b9"
        );
    }

    #[test]
    fn encodes_keys_the_way_sigv4_expects() {
        assert_eq!(encode("objects/ab/cd", false), "objects/ab/cd");
        assert_eq!(
            encode("refs/heads/ana/lr sweep", false),
            "refs/heads/ana/lr%20sweep"
        );
        assert_eq!(encode("a/b", true), "a%2Fb");
    }
}
