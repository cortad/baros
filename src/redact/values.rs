//! Credentials recognized by their shape or their place: access tokens, the user and password
//! of URLs, and `user:password` given to a flag.

use super::MASK;

/// Prefixes of access tokens that are recognizable on their own, with the fewest characters
/// that follow the prefix in a real token.
const TOKEN_SHAPES: [(&str, usize); 22] = [
    ("hf_", 30),
    ("ghp_", 30),
    ("gho_", 30),
    ("ghu_", 30),
    ("ghs_", 30),
    ("ghr_", 30),
    ("github_pat_", 30),
    ("glpat-", 20),
    ("sk-", 32),
    ("sk_live_", 20),
    ("sk_test_", 20),
    ("rk_live_", 20),
    ("rk_test_", 20),
    ("xoxb-", 20),
    ("xoxp-", 20),
    ("xoxa-", 20),
    ("AKIA", 16),
    ("ASIA", 16),
    ("AIza", 30),
    ("npm_", 30),
    ("pypi-", 50),
    ("r8_", 30),
];

/// `text` with every value shaped like one of the [`TOKEN_SHAPES`] masked, wherever it stands.
pub(super) fn mask_token_shapes(text: &str, masked: &mut Vec<String>) -> String {
    let in_token = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'scan: while let Some(c) = rest.chars().next() {
        let starts_word = out
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_ascii_alphanumeric() && before != '_');
        if starts_word {
            for (prefix, fewest) in TOKEN_SHAPES {
                let Some(body) = rest.strip_prefix(prefix) else {
                    continue;
                };
                let len = body.find(|c: char| !in_token(c)).unwrap_or(body.len());
                if len >= fewest {
                    masked.push("a value shaped like an access token".to_owned());
                    out.push_str(MASK);
                    rest = &body[len..];
                    continue 'scan;
                }
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// `-u`, `-U` and long flags whose last word is `user`, such as `--user` and `--proxy-user`.
pub(super) fn is_user_flag(flag: &str) -> bool {
    matches!(flag, "-u" | "-U")
        || (flag.starts_with("--") && flag.rsplit(['-', '_']).next() == Some("user"))
}

/// `user:password` with the password masked. `1000:1000` is kept for the container tools,
/// which take a user and group that way, and so is a URL with a scheme a package installs from,
/// such as `pip install -U git+https://...` takes.
pub(super) fn mask_password(value: &str, takes_ids: bool) -> Option<String> {
    if let Some(quote) = ['"', '\'']
        .into_iter()
        .find(|&q| value.len() >= 2 && value.starts_with(q) && value.ends_with(q))
    {
        let kept = mask_password(&value[1..value.len() - 1], takes_ids)?;
        return Some(format!("{quote}{kept}{quote}"));
    }
    let (user, password) = value.split_once(':')?;
    let scheme = user.rsplit('+').next().unwrap_or(user);
    if password.starts_with("//") && matches!(scheme, "http" | "https" | "git" | "ssh" | "file") {
        return None;
    }
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if takes_ids && numeric(user) && numeric(password) {
        return None;
    }
    Some(format!("{user}:{MASK}"))
}

/// Whether `arg` is a user flag with its `user:password` attached, as in `-uname:password` or
/// `--user=name:password`.
pub(super) fn is_attached_user(arg: &str) -> bool {
    attached_user(arg).is_some_and(|(_, value)| value.contains(':'))
}

fn attached_user(arg: &str) -> Option<(&str, &str)> {
    match arg.split_once('=') {
        Some((flag, value)) if is_user_flag(flag) => Some((flag, value)),
        _ if (arg.starts_with("-u") || arg.starts_with("-U"))
            && !arg.starts_with("--")
            && arg.len() > 2 =>
        {
            Some(arg.split_at(2))
        }
        _ => None,
    }
}

/// `-uname:password`, `--user=name:password` and the like, quoted or not and possibly as the
/// value of another flag's `=`, with the password masked. A user with a space before the colon
/// could as well be a user followed by more flags, so then everything after the flag is.
pub(super) fn redact_attached_user(
    arg: &str,
    takes_ids: bool,
    masked: &mut Vec<String>,
) -> Option<String> {
    if let Some((flag, value)) = attached_user(arg) {
        let separator = &arg[flag.len()..arg.len() - value.len()];
        let kept = match value.split_once(':') {
            Some((user, _)) if user.contains(char::is_whitespace) => Some(MASK.to_owned()),
            _ => mask_password(value, takes_ids),
        };
        if let Some(kept) = kept {
            masked.push(format!("{flag} password"));
            return Some(format!("{flag}{separator}{kept}"));
        }
    }
    let (name, rest) = arg.split_once('=')?;
    redact_attached_user(rest, takes_ids, masked).map(|inner| format!("{name}={inner}"))
}

pub(super) fn redact_userinfo(arg: &str, masked: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(arg.len());
    let mut rest = arg;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        match userinfo_end(tail) {
            Some(at) => {
                out.push_str(MASK);
                masked.push("a URL's user and password".to_owned());
                rest = &tail[at..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// Where the user and password of a URL end, at their `@`, if it has them. A password can hold
/// a `/` or `#` it should have escaped, so an authority that starts as `user:` followed by
/// anything but a port also ends at the last `@` before the URL does.
fn userinfo_end(url: &str) -> Option<usize> {
    let authority = url.find(['/', '?', '#', ' ']).unwrap_or(url.len());
    if let Some(at) = url[..authority].rfind('@') {
        return Some(at);
    }
    let (_, after_colon) = url[..authority].split_once(':')?;
    if after_colon.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let end = url
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\''))
        .unwrap_or(url.len());
    url[..end].rfind('@')
}
