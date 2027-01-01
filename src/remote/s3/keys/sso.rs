use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use ureq::Agent;

use super::sha1::sha1_hex;
use super::{Credentials, body, now, unix_time};
use crate::remote::s3::config::{
    Aws, aws_dir, endpoint_host, env, profile, profile_value, section_value,
};
use crate::remote::s3::is_region;
use crate::remote::s3::sign::encode;

const FROM: &str = "the SSO portal";

/// A role reached through IAM Identity Center. `aws sso login` caches the access token; this
/// exchanges it for the role's keys, as the AWS tools do.
pub(super) struct Sso {
    /// What the AWS CLI names the cached token after: the `sso_session`, or for profiles
    /// written before sessions existed, the `sso_start_url`.
    cache_key: String,
    account: String,
    role: String,
    portal: String,
}

impl Sso {
    pub(super) fn configured() -> Result<Option<Sso>> {
        let value = |key| profile_value(Aws::Config, key);
        let setting = |key| value(key).with_context(|| format!("the profile has no {key}"));
        let (cache_key, region) = match (value("sso_session"), value("sso_start_url")) {
            (Some(session), _) => {
                let section = format!("sso-session {session}");
                let region = section_value(Aws::Config, &section, "sso_region")
                    .with_context(|| format!("[{section}] in ~/.aws/config has no sso_region"))?;
                (session, region)
            }
            (None, Some(url)) => (url, setting("sso_region")?),
            (None, None) => return Ok(None),
        };
        let account = setting("sso_account_id")?;
        let role = setting("sso_role_name")?;
        let named = |b: u8| b.is_ascii_alphanumeric() || b"+=,.@_-".contains(&b);
        if !account.bytes().all(|b| b.is_ascii_digit()) || !role.bytes().all(named) {
            bail!("the profile's sso_account_id or sso_role_name is malformed");
        }
        if !is_region(&region) {
            bail!("{region:?} is not an SSO region");
        }
        let portal = match env("AWS_ENDPOINT_URL_SSO") {
            Some(url) => {
                let (scheme, host) = endpoint_host(&url)?;
                format!("{scheme}://{host}")
            }
            None => format!("https://portal.sso.{region}.amazonaws.com"),
        };
        Ok(Some(Sso {
            cache_key,
            account,
            role,
            portal,
        }))
    }

    pub(super) fn fetch(&self, agent: &Agent) -> Result<Credentials> {
        let aws = aws_dir().context("HOME is not set")?;
        self.fetch_with(&aws.join("sso/cache"), agent)
    }

    fn fetch_with(&self, cache: &Path, agent: &Agent) -> Result<Credentials> {
        let token = cached_token(cache, &self.cache_key)?;
        let url = format!(
            "{}/federation/credentials?account_id={}&role_name={}",
            self.portal,
            encode(&self.account, true),
            encode(&self.role, true)
        );
        let reply = agent
            .get(&url)
            .header("x-amz-sso_bearer_token", token)
            .call();
        let value: Value = serde_json::from_str(&body(reply, FROM)?)
            .context("the SSO portal answered something other than JSON")?;
        let role = value
            .get("roleCredentials")
            .context("the SSO portal gave no roleCredentials")?;
        let text = |name: &str| role.get(name).and_then(Value::as_str).map(str::to_owned);
        let required = |name: &str| text(name).with_context(|| format!("{FROM} gave no {name}"));
        let expires = role
            .get("expiration")
            .and_then(Value::as_i64)
            .map(|ms| ms / 1000);
        Credentials::new(
            required("accessKeyId")?,
            required("secretAccessKey")?,
            text("sessionToken"),
            expires,
            FROM,
        )
    }
}

/// The access token `aws sso login` cached, as long as it has not expired.
fn cached_token(cache: &Path, key: &str) -> Result<String> {
    let profile = profile();
    let login = match profile.as_str() {
        "default" => "run `aws sso login`".to_owned(),
        name => format!("run `aws sso login --profile {name}`"),
    };
    let path = cache.join(format!("{}.json", sha1_hex(key.as_bytes())));
    let Ok(text) = fs::read_to_string(&path) else {
        bail!("no SSO login is cached for this profile; {login}");
    };
    let cached: Value =
        serde_json::from_str(&text).with_context(|| format!("{} is not JSON", path.display()))?;
    let expires = cached
        .get("expiresAt")
        .and_then(Value::as_str)
        .and_then(unix_time);
    if !expires.is_some_and(|t| t > now()) {
        bail!("the SSO login for this profile has expired; {login}");
    }
    let token = cached.get("accessToken").and_then(Value::as_str);
    match token.filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic())) {
        Some(token) => Ok(token.to_owned()),
        None => bail!("{} holds no usable access token; {login}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_server::serve;
    use super::super::{agent, refusal};
    use super::*;

    const KEYS: &str = r#"{"roleCredentials": {"accessKeyId": "ASIAEXAMPLE", "secretAccessKey": "s3cr3t", "sessionToken": "t0ken", "expiration": 4102444800000}}"#;

    fn cache_with(key: &str, expires_at: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let json = format!(r#"{{"accessToken": "sso-token", "expiresAt": "{expires_at}"}}"#);
        let name = format!("{}.json", sha1_hex(key.as_bytes()));
        fs::write(dir.path().join(name), json).unwrap();
        dir
    }

    fn sso(portal: String) -> Sso {
        Sso {
            cache_key: "research".into(),
            account: "123456789012".into(),
            role: "Trainer".into(),
            portal,
        }
    }

    #[test]
    fn exchanges_the_cached_token_for_role_keys() {
        let server = serve(vec![(200, KEYS.into())]);
        let cache = cache_with("research", "2100-01-01T00:00:00Z");
        let keys = sso(server.url.clone())
            .fetch_with(cache.path(), &agent())
            .unwrap();
        assert_eq!(keys.access, "ASIAEXAMPLE");
        assert_eq!(keys.expires, Some(4_102_444_800));
        let request = server.requests.recv().unwrap();
        assert!(
            request.starts_with(
                "get /federation/credentials?account_id=123456789012&role_name=trainer "
            ),
            "{request}"
        );
        assert!(request.contains("x-amz-sso_bearer_token: sso-token"));
    }

    #[test]
    fn an_expired_or_missing_login_says_to_log_in() {
        let expired = cache_with("research", "2020-01-01T00:00:00Z");
        let error = refusal(sso(String::new()).fetch_with(expired.path(), &agent()));
        assert!(error.contains("has expired; run `aws sso login"), "{error}");
        let other = cache_with("another-session", "2100-01-01T00:00:00Z");
        let error = refusal(sso(String::new()).fetch_with(other.path(), &agent()));
        assert!(error.contains("no SSO login is cached"), "{error}");
    }
}
