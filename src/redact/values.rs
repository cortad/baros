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

/// Webhook URLs whose path after these is the whole credential: anyone who has it can post.
const WEBHOOKS: [&str; 3] = [
    "hooks.slack.com/",
    "discord.com/api/webhooks/",
    "discordapp.com/api/webhooks/",
];

const TOKEN: &str = "a value shaped like an access token";

/// `text` with every value shaped like a credential masked, wherever it stands: the
/// [`TOKEN_SHAPES`], JSON Web Tokens, Telegram bot tokens and the paths of [`WEBHOOKS`]. With
/// `aws`, set when an AWS access key id travels with `text`, so are AWS secret keys.
pub(super) fn mask_token_shapes(text: &str, aws: bool, masked: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let starts_word = out
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_ascii_alphanumeric() && before != '_');
        if starts_word && let Some((kept, end, notice)) = shape_at(rest, aws) {
            masked.push(notice.to_owned());
            out.push_str(&rest[..kept]);
            out.push_str(MASK);
            rest = &rest[end..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Whether `text` holds an AWS access key id. Its secret key has no shape of its own, only a
/// length, so it is recognized only next to one.
pub(super) fn holds_aws_key_id(text: &str) -> bool {
    ["AKIA", "ASIA"].into_iter().any(|prefix| {
        text.match_indices(prefix).any(|(at, _)| {
            let body = &text[at + prefix.len()..];
            body.find(|c: char| !c.is_ascii_uppercase() && !c.is_ascii_digit())
                .unwrap_or(body.len())
                >= 16
        })
    })
}

/// The credential `text` starts with: how much of it to keep, where it ends and what to tell
/// the user.
fn shape_at(text: &str, aws: bool) -> Option<(usize, usize, &'static str)> {
    for (prefix, fewest) in TOKEN_SHAPES {
        if let Some(body) = text.strip_prefix(prefix)
            && run(body, in_token) >= fewest
        {
            return Some((0, prefix.len() + run(body, in_token), TOKEN));
        }
    }
    for hook in WEBHOOKS {
        if let Some(path) = text.strip_prefix(hook)
            && run(path, in_path) > 0
        {
            return Some((hook.len(), hook.len() + run(path, in_path), "a webhook URL"));
        }
    }
    let secret = jwt_len(text)
        .or_else(|| telegram_len(text))
        .or_else(|| aws.then(|| aws_secret_len(text)).flatten())?;
    Some((0, secret, TOKEN))
}

fn in_token(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn in_path(c: char) -> bool {
    in_token(c) || matches!(c, '/' | '.' | '%' | '~')
}

/// How many characters `text` starts with that `ok` accepts.
fn run(text: &str, ok: fn(char) -> bool) -> usize {
    text.find(|c| !ok(c)).unwrap_or(text.len())
}

/// A JSON Web Token: a header that starts as `{"` does in base64url, a payload and a signature,
/// joined by dots. An unsigned token ends at its second dot.
fn jwt_len(text: &str) -> Option<usize> {
    if !text.starts_with("eyJ") {
        return None;
    }
    let header = run(text, in_token);
    let payload_at = header + 1;
    let payload = run(text.get(payload_at..)?, in_token);
    let signature_at = payload_at + payload + 1;
    let joined = text[header..].starts_with('.') && text[payload_at + payload..].starts_with('.');
    (joined && header >= 10 && payload >= 4)
        .then(|| signature_at + run(&text[signature_at..], in_token))
}

/// A Telegram bot token, `<bot id>:<35 or more characters>`, alone or after the `bot` its API
/// URLs put before it.
fn telegram_len(text: &str) -> Option<usize> {
    let body = text.strip_prefix("bot").unwrap_or(text);
    let id = run(body, |c| c.is_ascii_digit());
    let secret = run(body[id..].strip_prefix(':')?, in_token);
    ((6..=12).contains(&id) && secret >= 35).then(|| text.len() - body.len() + id + 1 + secret)
}

/// An AWS secret access key: exactly 40 characters of base64 with both cases, which a hex
/// digest such as a commit id never has.
fn aws_secret_len(text: &str) -> Option<usize> {
    let len = run(text, |c| c.is_ascii_alphanumeric() || c == '/' || c == '+');
    let word = &text[..len];
    let mixed = word.contains(|c: char| c.is_ascii_lowercase())
        && word.contains(|c: char| c.is_ascii_uppercase());
    (len == 40 && mixed).then_some(len)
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
