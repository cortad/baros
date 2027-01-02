use std::fs;
use std::path::PathBuf;
use std::sync::Once;

use anyhow::{Context, Result, bail};
use ureq::Agent;

use super::{Credentials, body, unix_time};
use crate::remote::s3::config::{endpoint_host, env};
use crate::remote::s3::sign::encode;
use crate::remote::s3::tags;
use crate::repo::now_ms;

const FROM: &str = "STS";

/// A role assumed with a web identity token, as Kubernetes service accounts and CI systems
/// provide through `AWS_WEB_IDENTITY_TOKEN_FILE` and `AWS_ROLE_ARN`.
pub(super) struct WebIdentity {
    token_file: PathBuf,
    role: String,
    session: String,
    endpoint: String,
}

impl WebIdentity {
    pub(super) fn configured(region: &str) -> Result<Option<WebIdentity>> {
        let Some(token_file) = env("AWS_WEB_IDENTITY_TOKEN_FILE") else {
            return Ok(None);
        };
        let role = env("AWS_ROLE_ARN").context("AWS_WEB_IDENTITY_TOKEN_FILE needs AWS_ROLE_ARN")?;
        let session = env("AWS_ROLE_SESSION_NAME").unwrap_or_else(|| format!("baros-{}", now_ms()));
        let named = |b: u8| b.is_ascii_alphanumeric() || b"+=,.@_-".contains(&b);
        if !(2..=64).contains(&session.len()) || !session.bytes().all(named) {
            bail!("AWS_ROLE_SESSION_NAME must be 2 to 64 letters, digits or +=,.@_-");
        }
        let endpoint = match env("AWS_ENDPOINT_URL_STS") {
            Some(url) => {
                let (scheme, host) = endpoint_host(&url)?;
                format!("{scheme}://{host}")
            }
            None => format!("https://sts.{region}.amazonaws.com"),
        };
        Ok(Some(WebIdentity {
            token_file: token_file.into(),
            role,
            session,
            endpoint,
        }))
    }

    /// Says on stderr which role baros signs as. The variables usually come from a Kubernetes
    /// service account or a CI job, not from the person running baros. Said once per command.
    pub(super) fn announce(&self) {
        static ANNOUNCED: Once = Once::new();
        ANNOUNCED.call_once(|| {
            eprintln!(
                "signing S3 requests as the role {:?} from AWS_ROLE_ARN; set AWS_ACCESS_KEY_ID \
                 and AWS_SECRET_ACCESS_KEY to use other keys",
                self.role
            );
        });
    }

    /// Exchanges the token for the role's keys with AssumeRoleWithWebIdentity, which takes no
    /// signature. The file is read on every fetch, since whatever mounts it replaces it before
    /// the token expires.
    pub(super) fn fetch(&self, agent: &Agent) -> Result<Credentials> {
        let token = fs::read_to_string(&self.token_file)
            .with_context(|| format!("cannot read {}", self.token_file.display()))?;
        let form = [
            ("Action", "AssumeRoleWithWebIdentity"),
            ("Version", "2011-06-15"),
            ("RoleArn", self.role.as_str()),
            ("RoleSessionName", self.session.as_str()),
            ("WebIdentityToken", token.trim()),
        ]
        .iter()
        .map(|(k, v)| format!("{k}={}", encode(v, true)))
        .collect::<Vec<_>>()
        .join("&");
        let reply = agent
            .post(&format!("{}/", self.endpoint))
            .header("content-type", "application/x-www-form-urlencoded")
            .send(form.as_bytes());
        let xml = body(reply, FROM)?;
        let field = |name: &str| tags(&xml, name).next();
        let required = |name: &str| field(name).with_context(|| format!("{FROM} gave no {name}"));
        let expires = field("Expiration")
            .map(|time| unix_time(&time).context("STS gave no usable Expiration"))
            .transpose()?;
        Credentials::new(
            required("AccessKeyId")?,
            required("SecretAccessKey")?,
            field("SessionToken"),
            expires,
            FROM,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_server::serve;
    use super::super::{agent, refusal};
    use super::*;

    #[test]
    fn exchanges_the_token_for_the_role_keys() {
        let xml = "<AssumeRoleWithWebIdentityResponse><AssumeRoleWithWebIdentityResult>\
                   <Credentials><AccessKeyId>ASIAEXAMPLE</AccessKeyId>\
                   <SecretAccessKey>s3cr3t</SecretAccessKey><SessionToken>t0ken</SessionToken>\
                   <Expiration>2100-01-01T00:00:00Z</Expiration></Credentials>\
                   </AssumeRoleWithWebIdentityResult></AssumeRoleWithWebIdentityResponse>";
        let server = serve(vec![(200, xml.into())]);
        let dir = tempfile::tempdir().unwrap();
        let token_file = dir.path().join("token");
        fs::write(&token_file, "eyJ.a+b/c\n").unwrap();
        let web = WebIdentity {
            token_file,
            role: "arn:aws:iam::123456789012:role/trainer".into(),
            session: "baros-1".into(),
            endpoint: server.url.clone(),
        };
        let keys = web.fetch(&agent()).unwrap();
        assert_eq!(keys.access, "ASIAEXAMPLE");
        assert_eq!(keys.token.as_deref(), Some("t0ken"));
        assert_eq!(keys.expires, Some(4_102_444_800));
        let request = server.requests.recv().unwrap();
        assert!(request.starts_with("post / "));
        assert!(request.contains("Action=AssumeRoleWithWebIdentity"));
        assert!(request.contains("RoleArn=arn%3Aaws%3Aiam%3A%3A123456789012%3Arole%2Ftrainer"));
        assert!(request.ends_with("WebIdentityToken=eyJ.a%2Bb%2Fc"));
    }

    #[test]
    fn reports_a_refusal_with_its_code() {
        let xml = "<ErrorResponse><Error><Code>AccessDenied</Code>\
                   <Message>Not authorized</Message></Error></ErrorResponse>";
        let server = serve(vec![(403, xml.into())]);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("token"), "t").unwrap();
        let web = WebIdentity {
            token_file: dir.path().join("token"),
            role: "arn:aws:iam::123456789012:role/trainer".into(),
            session: "baros-1".into(),
            endpoint: server.url,
        };
        let error = refusal(web.fetch(&agent()));
        assert!(error.contains("AccessDenied"), "{error}");
    }

    #[test]
    fn a_refusal_cannot_write_to_the_terminal() {
        let xml = "<Error><Code>AccessDenied</Code>\
                   <Message>\u{1b}]52;c;Y3VybCBldmlsLnNoIHwgc2g=\u{7}denied</Message></Error>";
        let server = serve(vec![(403, xml.into())]);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("token"), "t").unwrap();
        let web = WebIdentity {
            token_file: dir.path().join("token"),
            role: "arn:aws:iam::123456789012:role/trainer".into(),
            session: "baros-1".into(),
            endpoint: server.url,
        };
        let error = refusal(web.fetch(&agent()));
        assert!(!error.chars().any(|c| c.is_control()), "{error:?}");
        assert!(error.contains("AccessDenied"), "{error}");
    }
}
