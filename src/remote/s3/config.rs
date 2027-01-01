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

/// Profile settings that choose where the keys come from and that baros does not read yet.
const UNREAD: [&str; 3] = ["role_arn", "credential_source", "web_identity_token_file"];

pub(super) fn profile() -> String {
    env("AWS_PROFILE").unwrap_or_else(|| "default".to_owned())
}

/// Fails when the active profile cannot be used as the AWS tools would use it: `AWS_PROFILE`
/// names a profile neither file has, or the profile gets its keys in a way baros does not read.
/// Either way baros would fall through to other keys, under a principal nobody chose.
pub(super) fn check_profile() -> Result<()> {
    let name = profile();
    let found = [Aws::Config, Aws::Credentials].map(|file| section(file, &section_name(file)));
    if name != "default" && found.iter().all(Option::is_none) {
        bail!(
            "AWS_PROFILE is {name}, but neither ~/.aws/config nor ~/.aws/credentials has that profile"
        );
    }
    let mut settings = found.iter().flatten().flatten();
    if let Some((key, _)) = settings.find(|(k, _)| UNREAD.contains(&k.as_str())) {
        bail!(
            "the profile {name} uses {key}, which baros does not read yet; set credential_process = aws configure export-credentials --profile {name} --format process in a profile of its own"
        );
    }
    Ok(())
}

/// A value of the active profile (`AWS_PROFILE`, or `default`) in one of the AWS tools' INI
/// files.
pub(super) fn profile_value(file: Aws, key: &str) -> Option<String> {
    section_value(file, &section_name(file), key)
}

/// The config file names sections `[profile name]`, the credentials file `[name]`, and both
/// name the default profile `[default]`.
fn section_name(file: Aws) -> String {
    let profile = profile();
    match file {
        Aws::Config if profile != "default" => format!("profile {profile}"),
        _ => profile,
    }
}

/// A value in a named section of one of the AWS tools' INI files.
pub(super) fn section_value(file: Aws, name: &str, key: &str) -> Option<String> {
    let (_, value) = section(file, name)?.into_iter().find(|(k, _)| k == key)?;
    Some(value).filter(|v| !v.is_empty())
}

/// The `key = value` lines of a section in one of the AWS tools' INI files, or `None` when the
/// file or the section does not exist.
fn section(file: Aws, name: &str) -> Option<Vec<(String, String)>> {
    let (variable, default) = match file {
        Aws::Config => ("AWS_CONFIG_FILE", "config"),
        Aws::Credentials => ("AWS_SHARED_CREDENTIALS_FILE", "credentials"),
    };
    let path = env(variable)
        .map(PathBuf::from)
        .or_else(|| aws_dir().map(|dir| dir.join(default)))?;
    let text = std::fs::read_to_string(path).ok()?;
    let mut found: Option<Vec<(String, String)>> = None;
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = header.trim() == name;
            if inside && found.is_none() {
                found = Some(Vec::new());
            }
        } else if inside
            && let Some(pairs) = found.as_mut()
            && let Some((key, value)) = line.split_once('=')
        {
            pairs.push((key.trim().to_owned(), value.trim().to_owned()));
        }
    }
    found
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
