//! Where a bucket is and which profile is asking, read the way the AWS tools read them.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};

pub(super) fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The scheme and authority of a bucket endpoint URL. Plain HTTP is accepted only for this
/// machine, so credentials and data never cross a network unencrypted.
pub(super) fn endpoint_host(url: &str) -> Result<(&'static str, String)> {
    let (scheme, host, path) = split(url)?;
    if !path.is_empty() {
        bail!("the S3 endpoint {url} must be a scheme and host, such as https://s3.example.com");
    }
    match scheme {
        "https" => Ok(("https", host.to_owned())),
        "http" if is_local(host_name(url, host)?) => Ok(("http", host.to_owned())),
        _ => bail!("the S3 endpoint {url} must use https"),
    }
}

/// The scheme, authority and the rest of a URL, refusing user info, which has no use here.
fn split(url: &str) -> Result<(&str, &str, &str)> {
    let (scheme, rest) = url
        .split_once("://")
        .with_context(|| format!("{url} is not a URL"))?;
    let (host, path) = rest.find('/').map_or((rest, ""), |at| rest.split_at(at));
    let path = if path == "/" { "" } else { path };
    if host.is_empty() || host.contains(['?', '#', '@']) {
        bail!("{url} is not a usable URL");
    }
    Ok((scheme, host, path))
}

/// The host of an authority, without its port and, for IPv6, its brackets.
fn host_name<'a>(url: &str, host: &'a str) -> Result<&'a str> {
    let Some(rest) = host.strip_prefix('[') else {
        return Ok(host.rsplit_once(':').map_or(host, |(name, _)| name));
    };
    match rest.split_once(']') {
        Some((inside, "")) => Ok(inside),
        Some((inside, port))
            if port
                .strip_prefix(':')
                .is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit())) =>
        {
            Ok(inside)
        }
        _ => bail!("{url} is not a usable URL"),
    }
}

fn is_local(name: &str) -> bool {
    matches!(name, "localhost" | "127.0.0.1" | "::1")
}

#[derive(Clone, Copy)]
pub(super) enum Aws {
    Config,
    Credentials,
}

pub(super) fn profile() -> String {
    env("AWS_PROFILE").unwrap_or_else(|| "default".to_owned())
}

/// A value of the active profile (`AWS_PROFILE`, or `default`) in one of the AWS tools' INI
/// files. The config file names sections `[profile name]`, the credentials file `[name]`.
pub(super) fn profile_value(file: Aws, key: &str) -> Option<String> {
    let profile = profile();
    let section = match file {
        Aws::Config if profile != "default" => format!("profile {profile}"),
        _ => profile,
    };
    section_value(file, &section, key)
}

/// A value in a named section of one of the AWS tools' INI files.
pub(super) fn section_value(file: Aws, section: &str, key: &str) -> Option<String> {
    let (variable, name) = match file {
        Aws::Config => ("AWS_CONFIG_FILE", "config"),
        Aws::Credentials => ("AWS_SHARED_CREDENTIALS_FILE", "credentials"),
    };
    let path = env(variable)
        .map(PathBuf::from)
        .or_else(|| aws_dir().map(|dir| dir.join(name)))?;
    let text = std::fs::read_to_string(path).ok()?;
    let mut current = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            current = header.trim().to_owned();
        } else if current == section
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().to_owned()).filter(|v| !v.is_empty());
        }
    }
    None
}

/// `~/.aws`, where the AWS tools keep their files.
pub(super) fn aws_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".aws"))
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
        assert!(endpoint_host("https://abc.r2.cloudflarestorage.com/").is_ok());
        assert!(endpoint_host("http://storage.example.com").is_err());
        assert!(endpoint_host("https://user@host/path").is_err());
        assert!(endpoint_host("https://host/path").is_err());
        assert!(endpoint_host("http://169.254.169.254").is_err());
    }
}
