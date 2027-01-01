use anyhow::{Context, Result};
use ureq::Body;
use ureq::http::{Response, StatusCode};

use super::retry::Backoff;
use super::{Bucket, Signed};
use crate::object::MAX_OBJECT;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Method {
    Get,
    Head,
    Put,
    Delete,
}

impl Method {
    fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        }
    }
}

/// A reply with its body read in full, so a connection that drops partway through a body is
/// retried like one that never answered.
pub(super) struct Reply {
    pub(super) status: StatusCode,
    pub(super) etag: String,
    pub(super) region: Option<String>,
    pub(super) body: Vec<u8>,
    /// Whether an earlier attempt failed. The bucket may have carried that one out and lost
    /// only its reply, so a refused conditional write might be refusing this request's own.
    pub(super) retried: bool,
}

impl Bucket {
    /// Sends a request and reads its reply, trying again after throttling, server errors and
    /// transport failures. Every method the remote uses is safe to repeat: reads change
    /// nothing, object keys are hashes of their bytes, and refs move by conditional writes.
    pub(super) fn request(
        &self,
        method: Method,
        target: &Signed,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Reply> {
        let mut backoff = Backoff::new();
        loop {
            let outcome = self.attempt(method, target, headers, body);
            let again = match &outcome {
                Ok(reply) => transient(method, reply.status),
                Err(error) => transport(error),
            };
            if !again || !backoff.wait() {
                let mut reply = outcome.with_context(|| format!("cannot reach {}", self.host))?;
                reply.retried = backoff.retried();
                return Ok(reply);
            }
        }
    }

    fn attempt(
        &self,
        method: Method,
        target: &Signed,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Reply, ureq::Error> {
        let mut url = format!("{}://{}{}", self.scheme, self.host, target.path);
        if !target.query.is_empty() {
            url.push('?');
            url.push_str(&target.query);
        }
        let signature = self.signature(method.as_str(), target, body);
        let all = signature
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .chain(headers.iter().copied());
        let response = match method {
            Method::Get => all
                .fold(self.agent.get(&url), |r, (k, v)| r.header(k, v))
                .call(),
            Method::Head => all
                .fold(self.agent.head(&url), |r, (k, v)| r.header(k, v))
                .call(),
            Method::Delete => all
                .fold(self.agent.delete(&url), |r, (k, v)| r.header(k, v))
                .call(),
            Method::Put => all
                .fold(self.agent.put(&url), |r, (k, v)| r.header(k, v))
                .send(body),
        }?;
        read(method, response)
    }
}

fn read(method: Method, mut response: Response<Body>) -> Result<Reply, ureq::Error> {
    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let etag = header("etag").unwrap_or_default();
    let region = header("x-amz-bucket-region");
    let body = match method {
        Method::Head => Vec::new(),
        _ => response
            .body_mut()
            .with_config()
            .limit(MAX_OBJECT)
            .read_to_vec()?,
    };
    Ok(Reply {
        status: response.status(),
        etag,
        region,
        body,
        retried: false,
    })
}

/// Throttling, server errors, and the conflict S3 answers when conditional writes to one key
/// overlap.
fn transient(method: Method, status: StatusCode) -> bool {
    let code = status.as_u16();
    code == 429
        || (status.is_server_error() && code != 501)
        || (method == Method::Put && code == 409)
}

fn transport(error: &ureq::Error) -> bool {
    matches!(
        error,
        ureq::Error::Io(_)
            | ureq::Error::Timeout(_)
            | ureq::Error::ConnectionFailed
            | ureq::Error::HostNotFound
            | ureq::Error::Protocol(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_what_a_busy_bucket_answers() {
        let status = |code| StatusCode::from_u16(code).unwrap();
        for code in [429, 500, 502, 503, 504] {
            assert!(transient(Method::Get, status(code)), "{code}");
        }
        for code in [200, 301, 400, 403, 404, 412, 501] {
            assert!(!transient(Method::Put, status(code)), "{code}");
        }
        assert!(transient(Method::Put, status(409)));
        assert!(!transient(Method::Get, status(409)));
    }
}
