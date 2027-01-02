//! The Hub's answers, read as untrusted input. Every field is checked before it is used, and an
//! answer that would send bytes somewhere unencrypted, or ask for more requests than the upload
//! needs, is refused.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

use crate::output::clean;

/// The most parts one object may be split into, as on S3.
pub const MAX_PARTS: u64 = 10_000;
/// The longest URL taken from an answer.
const MAX_URL: usize = 8192;
/// The most headers an answer may ask to be sent with one upload.
const MAX_HEADERS: usize = 32;
/// How much of the Hub's own error text an error repeats.
const MAX_ERROR_TEXT: usize = 300;

/// How the Hub wants a file: inline in the commit, as an LFS object, or not at all because the
/// repository's `.gitignore` leaves it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Regular,
    Lfs,
    Ignored,
}

/// Reads the answer to a preupload request: the mode of each of `paths`, in their order.
pub fn upload_modes(body: &[u8], paths: &[&str]) -> Result<Vec<Mode>> {
    let value: Value = serde_json::from_slice(body).context("the Hub's answer is not JSON")?;
    let files = value
        .get("files")
        .and_then(Value::as_array)
        .context("the Hub's answer lists no files")?;
    let index: HashMap<&str, usize> = paths.iter().enumerate().map(|(i, p)| (*p, i)).collect();
    let mut modes = vec![None; paths.len()];
    for file in files {
        let path = file.get("path").and_then(Value::as_str).unwrap_or_default();
        let at = *index
            .get(path)
            .context("the Hub answered for a file it was not asked about")?;
        let ignored = file.get("shouldIgnore").and_then(Value::as_bool) == Some(true);
        let mode = match file.get("uploadMode").and_then(Value::as_str) {
            _ if ignored => Mode::Ignored,
            Some("lfs") => Mode::Lfs,
            Some("regular") => Mode::Regular,
            _ => bail!("the Hub gave no upload mode for {}", clean(path)),
        };
        if modes[at].replace(mode).is_some() {
            bail!("the Hub answered twice for {}", clean(path));
        }
    }
    modes
        .into_iter()
        .collect::<Option<_>>()
        .context("the Hub did not answer for every file")
}

/// A URL to send to, with the headers the Hub asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub href: String,
    pub header: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Upload {
    /// The Hub has the object already.
    Present,
    /// One request with the whole object.
    Whole(Link),
    /// Parts of `chunk` bytes, the last one shorter, each to its own URL, and then a request to
    /// `complete` that lists them.
    Parts {
        chunk: u64,
        parts: Vec<String>,
        complete: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub upload: Upload,
    pub verify: Option<Link>,
}

/// Reads the answer to an LFS batch request for `objects`, each a SHA-256 in hex and a size,
/// and returns what to do with each, in their order.
pub fn batch(body: &[u8], objects: &[(String, u64)]) -> Result<Vec<Action>> {
    let value: Value = serde_json::from_slice(body).context("the Hub's answer is not JSON")?;
    let answered = value
        .get("objects")
        .and_then(Value::as_array)
        .context("the Hub's answer lists no objects")?;
    let index: HashMap<&str, usize> = objects
        .iter()
        .enumerate()
        .map(|(i, (oid, _))| (oid.as_str(), i))
        .collect();
    let mut actions = vec![None; objects.len()];
    for object in answered {
        let oid = object
            .get("oid")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let at = *index
            .get(oid)
            .context("the Hub answered for an object it was not asked about")?;
        let size = objects[at].1;
        if object.get("size").and_then(Value::as_u64) != Some(size) {
            bail!("the Hub gave another size for object {}", &oid[..12]);
        }
        if let Some(error) = object.get("error") {
            bail!(
                "the Hub refused object {}: {} {}",
                &oid[..12],
                error
                    .get("code")
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                text(error.get("message"))
            );
        }
        let action = read_action(object.get("actions"), size)
            .with_context(|| format!("the Hub's answer for object {}", &oid[..12]))?;
        if actions[at].replace(action).is_some() {
            bail!("the Hub answered twice for object {}", &oid[..12]);
        }
    }
    actions
        .into_iter()
        .collect::<Option<_>>()
        .context("the Hub did not answer for every object")
}

fn read_action(actions: Option<&Value>, size: u64) -> Result<Action> {
    let Some(upload) = actions.and_then(|a| a.get("upload")) else {
        return Ok(Action {
            upload: Upload::Present,
            verify: None,
        });
    };
    let verify = actions
        .and_then(|a| a.get("verify"))
        .map(link)
        .transpose()?;
    let header = upload.get("header").and_then(Value::as_object);
    let upload = match header.filter(|h| h.contains_key("chunk_size")) {
        Some(header) => parts(header, href(upload)?, size)?,
        None => Upload::Whole(link(upload)?),
    };
    Ok(Action { upload, verify })
}

/// A multipart upload: `chunk_size` and one URL per part under keys `1` to `n`, written with
/// leading zeros as the Hub does, where `n` is what the size needs.
fn parts(header: &Map<String, Value>, complete: String, size: u64) -> Result<Upload> {
    let chunk = match &header["chunk_size"] {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
    .filter(|&c| c > 0)
    .context("a part size that is not a positive number")?;
    let count = size.div_ceil(chunk);
    if count == 0 || count > MAX_PARTS {
        bail!("{count} parts for an object of {size} bytes");
    }
    let mut parts = vec![None; count as usize];
    for (key, value) in header.iter().filter(|(k, _)| *k != "chunk_size") {
        let number: usize = key
            .parse()
            .ok()
            .filter(|_| key.bytes().all(|b| b.is_ascii_digit()))
            .context("a part that is not numbered")?;
        let slot = number
            .checked_sub(1)
            .and_then(|i| parts.get_mut(i))
            .context("a part number beyond the object's parts")?;
        let url = value
            .as_str()
            .filter(|u| usable(u))
            .context("a part URL baros does not send to")?;
        if slot.replace(url.to_owned()).is_some() {
            bail!("part {number} given twice");
        }
    }
    let parts = parts
        .into_iter()
        .collect::<Option<_>>()
        .context("a part with no URL")?;
    Ok(Upload::Parts {
        chunk,
        parts,
        complete,
    })
}

fn link(value: &Value) -> Result<Link> {
    let href = href(value)?;
    let mut header = Vec::new();
    if let Some(map) = value.get("header").and_then(Value::as_object) {
        if map.len() > MAX_HEADERS {
            bail!("{} headers asked for", map.len());
        }
        for (name, value) in map {
            let value = value.as_str().unwrap_or_default();
            if !is_header(name, value) {
                bail!("a header baros does not send");
            }
            header.push((name.clone(), value.to_owned()));
        }
    }
    Ok(Link { href, header })
}

fn href(value: &Value) -> Result<String> {
    value
        .get("href")
        .and_then(Value::as_str)
        .filter(|u| usable(u))
        .map(str::to_owned)
        .context("a URL baros does not send to")
}

/// A header an answer may ask for: a plain name and printable value, and none of those baros
/// sets itself to frame the request.
fn is_header(name: &str, value: &str) -> bool {
    const FRAMING: [&str; 4] = ["host", "content-length", "transfer-encoding", "connection"];
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        && value.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        && !FRAMING.iter().any(|f| name.eq_ignore_ascii_case(f))
}

/// Whether baros sends to `url`: HTTPS, or plain HTTP to this machine only, with no user info
/// and nothing but printable ASCII.
pub fn usable(url: &str) -> bool {
    let (secure, rest) = match url.split_once("://") {
        Some(("https", rest)) => (true, rest),
        Some(("http", rest)) => (false, rest),
        _ => return false,
    };
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    url.len() <= MAX_URL
        && url.bytes().all(|b| b.is_ascii_graphic())
        && !authority.is_empty()
        && !authority.contains('@')
        && (secure || is_loopback(authority))
}

fn is_loopback(authority: &str) -> bool {
    let (host, port) = match authority.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((host, "")) => (host, None),
            Some((host, port)) => match port.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None => return false,
            },
            None => return false,
        },
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    port.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// The commit a commit request made, when the answer names one.
pub fn commit_oid(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let oid = value.get("commitOid")?.as_str()?;
    let hex = matches!(oid.len(), 40 | 64)
        && oid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    hex.then(|| oid.to_owned())
}

/// The Hub's explanation in an error answer, made safe to print.
pub fn error_text(body: &[u8]) -> String {
    let value: Option<Value> = serde_json::from_slice(body).ok();
    text(value.as_ref().and_then(|v| v.get("error")))
}

fn text(value: Option<&Value>) -> String {
    let text = value.and_then(Value::as_str).unwrap_or_default();
    clean(&text.chars().take(MAX_ERROR_TEXT).collect::<String>())
}

/// Standard base64 with padding, as the Hub reads file contents and samples.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let bits = group
            .iter()
            .enumerate()
            .fold(0u32, |bits, (i, &b)| bits | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= group.len() {
                out.push(ALPHABET[(bits >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
