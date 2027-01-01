//! Where a bucket is and who is asking: the endpoint, region and keys, read the way the AWS
//! tools read them.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};

pub(super) struct Credentials {
    pub(super) access: String,
    pub(super) secret: String,
    pub(super) token: Option<String>,
}

pub(super) fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The scheme and authority of an endpoint URL. Plain HTTP is accepted only for this machine,
/// so credentials and data never cross a network unencrypted.
pub(super) fn endpoint_host(url: &str) -> Result<(&'static str, String)> {
    let (scheme, rest) = url
        .split_once("://")
        .with_context(|| format!("{url} is not a URL"))?;
    let host = rest.trim_end_matches('/');
    if host.is_empty() || host.contains(['/', '?', '#', '@']) {
        bail!("the S3 endpoint {url} must be a scheme and host, such as https://s3.example.com");
    }
    let name = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((inside, "")) => inside,
            Some((inside, port))
                if port
                    .strip_prefix(':')
                    .is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit())) =>
            {
                inside
            }
            _ => bail!("{url} is not a usable S3 endpoint"),
        },
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };
    match scheme {
        "https" => Ok(("https", host.to_owned())),
        "http" if matches!(name, "localhost" | "127.0.0.1" | "::1") => {
            Ok(("http", host.to_owned()))
        }
        _ => bail!("the S3 endpoint {url} must use https"),
    }
}

pub(super) fn credentials() -> Result<Credentials> {
    if let (Some(access), Some(secret)) = (env("AWS_ACCESS_KEY_ID"), env("AWS_SECRET_ACCESS_KEY")) {
        return Ok(Credentials {
            access,
            secret,
            token: env("AWS_SESSION_TOKEN"),
        });
    }
    let key = |name| profile_value(Aws::Credentials, name);
    match (key("aws_access_key_id"), key("aws_secret_access_key")) {
        (Some(access), Some(secret)) => Ok(Credentials {
            access,
            secret,
            token: key("aws_session_token"),
        }),
        _ => bail!(
            "no S3 credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY, or add them to the active profile in ~/.aws/credentials"
        ),
    }
}

#[derive(Clone, Copy)]
pub(super) enum Aws {
    Config,
    Credentials,
}

/// A value of the active profile (`AWS_PROFILE`, or `default`) in one of the AWS tools' INI
/// files. The config file names sections `[profile name]`, the credentials file `[name]`.
pub(super) fn profile_value(file: Aws, key: &str) -> Option<String> {
    let profile = env("AWS_PROFILE").unwrap_or_else(|| "default".to_owned());
    let (variable, name, section) = match file {
        Aws::Config if profile != "default" => {
            ("AWS_CONFIG_FILE", "config", format!("profile {profile}"))
        }
        Aws::Config => ("AWS_CONFIG_FILE", "config", profile),
        Aws::Credentials => ("AWS_SHARED_CREDENTIALS_FILE", "credentials", profile),
    };
    let path = env(variable).map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".aws").join(name))
    })?;
    let text = std::fs::read_to_string(path).ok()?;
    let mut current = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            current = header.trim().to_owned();
        } else if current == section
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_only_for_this_machine() {
        assert!(endpoint_host("http://localhost:9000").is_ok());
        assert!(endpoint_host("http://[::1]:9000").is_ok());
        assert!(endpoint_host("http://[::1]").is_ok());
        assert!(endpoint_host("http://[::1]x").is_err());
        assert!(endpoint_host("https://abc.r2.cloudflarestorage.com").is_ok());
        assert!(endpoint_host("http://storage.example.com").is_err());
        assert!(endpoint_host("https://user@host/path").is_err());
    }
}
