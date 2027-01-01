use std::fs;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use ureq::Agent;

use super::{Credentials, body};
use crate::remote::s3::config::{credential_url, env};

const FIELDS: [&str; 4] = ["AccessKeyId", "SecretAccessKey", "Token", "Expiration"];
const CONTAINER: &str = "the container credentials endpoint";
const INSTANCE: &str = "the EC2 instance metadata service";

/// Keys served to a task or pod: on ECS at `AWS_CONTAINER_CREDENTIALS_RELATIVE_URI` under
/// 169.254.170.2, elsewhere (EKS Pod Identity among others) at
/// `AWS_CONTAINER_CREDENTIALS_FULL_URI`, with an authorization token.
pub(super) struct Container {
    url: String,
}

impl Container {
    pub(super) fn configured() -> Result<Option<Container>> {
        let relative = env("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI");
        let url = match (relative, env("AWS_CONTAINER_CREDENTIALS_FULL_URI")) {
            (Some(path), _) if path.starts_with('/') => format!("http://169.254.170.2{path}"),
            (Some(path), _) => {
                bail!("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI {path:?} must start with /")
            }
            (None, Some(url)) => url,
            (None, None) => return Ok(None),
        };
        let url = credential_url(&url)?;
        Ok(Some(Container { url }))
    }

    pub(super) fn fetch(&self, agent: &Agent) -> Result<Credentials> {
        let mut request = agent.get(&self.url);
        if let Some(token) = authorization()? {
            request = request.header("authorization", token);
        }
        parse(&body(request.call(), CONTAINER)?, CONTAINER)
    }
}

/// The token the container endpoint expects. The file is read on every fetch, since the agent
/// that writes it replaces it before the token expires.
fn authorization() -> Result<Option<String>> {
    let token = match env("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE") {
        Some(path) => {
            let text = fs::read_to_string(&path).with_context(|| format!("cannot read {path}"))?;
            Some(text.trim().to_owned())
        }
        None => env("AWS_CONTAINER_AUTHORIZATION_TOKEN"),
    };
    let printable = |t: &str| t.bytes().all(|b| b.is_ascii_graphic() || b == b' ');
    if token.as_deref().is_some_and(|t| !printable(t)) {
        bail!("the container authorization token is malformed");
    }
    Ok(token)
}

/// The instance metadata service: `AWS_EC2_METADATA_SERVICE_ENDPOINT`, or its IPv4 or IPv6
/// address as `AWS_EC2_METADATA_SERVICE_ENDPOINT_MODE` says.
pub(super) fn instance_endpoint() -> Result<String> {
    let mode = env("AWS_EC2_METADATA_SERVICE_ENDPOINT_MODE");
    let url = match (env("AWS_EC2_METADATA_SERVICE_ENDPOINT"), mode) {
        (Some(url), _) => url,
        (None, Some(mode)) if mode.eq_ignore_ascii_case("ipv6") => "http://[fd00:ec2::254]".into(),
        _ => "http://169.254.169.254".into(),
    };
    credential_url(url.trim_end_matches('/'))
}

/// The instance role's keys through IMDSv2: a session token, then the role's name, then the
/// role's keys.
pub(super) fn instance(endpoint: &str, agent: &Agent) -> Result<Credentials> {
    let token = agent
        .put(&format!("{endpoint}/latest/api/token"))
        .header("x-aws-ec2-metadata-token-ttl-seconds", "21600")
        .send_empty();
    let token = body(token, INSTANCE)?;
    let token = token.trim();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        bail!("{INSTANCE} gave a malformed session token");
    }
    let get = |name: &str| {
        let url = format!("{endpoint}/latest/meta-data/iam/security-credentials/{name}");
        let reply = agent
            .get(&url)
            .header("x-aws-ec2-metadata-token", token)
            .call();
        body(reply, INSTANCE)
    };
    let roles = get("")?;
    let role = roles.lines().next().unwrap_or_default().trim();
    let named = |b: u8| b.is_ascii_alphanumeric() || b"+=,.@_-".contains(&b);
    if role.is_empty() || !role.bytes().all(named) {
        bail!("this instance has no usable IAM role");
    }
    parse(&get(role)?, INSTANCE)
}

fn parse(text: &str, from: &str) -> Result<Credentials> {
    let value: Value = serde_json::from_str(text)
        .with_context(|| format!("{from} answered something other than JSON"))?;
    let code = value.get("Code").and_then(Value::as_str);
    if let Some(code) = code.filter(|c| *c != "Success") {
        bail!("{from} answered {code}");
    }
    Credentials::from_json(&value, FIELDS, from)
}

#[cfg(test)]
mod tests {
    use super::super::agent;
    use super::super::test_server::serve;
    use super::*;

    const KEYS: &str = r#"{"Code": "Success", "AccessKeyId": "ASIAEXAMPLE", "SecretAccessKey": "s3cr3t", "Token": "t0ken", "Expiration": "2100-01-01T00:00:00Z"}"#;

    #[test]
    fn asks_the_instance_for_a_session_token_first() {
        let server = serve(vec![
            (200, "session".into()),
            (200, "trainer-role\n".into()),
            (200, KEYS.into()),
        ]);
        let keys = instance(&server.url, &agent()).unwrap();
        assert_eq!(keys.access, "ASIAEXAMPLE");
        assert_eq!(keys.token.as_deref(), Some("t0ken"));
        assert_eq!(keys.expires, Some(4_102_444_800));
        let requests: Vec<String> = server.requests.iter().collect();
        assert!(requests[0].starts_with("put /latest/api/token "));
        assert!(requests[0].contains("x-aws-ec2-metadata-token-ttl-seconds: 21600"));
        assert!(requests[1].starts_with("get /latest/meta-data/iam/security-credentials/ "));
        assert!(requests[2].contains("/security-credentials/trainer-role "));
        assert!(requests[2].contains("x-aws-ec2-metadata-token: session"));
    }

    #[test]
    fn refuses_a_role_name_that_would_change_the_path() {
        let server = serve(vec![(200, "session".into()), (200, "../x".into())]);
        assert!(instance(&server.url, &agent()).is_err());
    }

    #[test]
    fn refuses_a_session_token_that_is_not_one_header_value() {
        let server = serve(vec![(200, "two\twords".into())]);
        assert!(instance(&server.url, &agent()).is_err());
        assert_eq!(server.requests.iter().count(), 1);
    }

    #[test]
    fn reads_container_credentials() {
        let server = serve(vec![(200, KEYS.into())]);
        let container = Container {
            url: format!("{}/v1/credentials", server.url),
        };
        assert_eq!(container.fetch(&agent()).unwrap().secret, "s3cr3t");
        let failing = serve(vec![(500, String::new())]);
        let container = Container { url: failing.url };
        assert!(container.fetch(&agent()).is_err());
    }
}
