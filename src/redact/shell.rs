//! Reading shell command lines the way a shell splits them, for masking inside `sh -c`.

use super::values::{is_attached_user, is_user_flag};
use super::{MASK, is_secret};

/// Whether an argument with whitespace is one value that runs to its end: a `Name: value`, or
/// outside a script a credential's `NAME=value` or a user flag's attached `user:password`,
/// either possibly as the value of `--flag=`. A shell has already made such an argument one
/// word, so its spaces belong to the value. Any other argument with whitespace is a command
/// line, as `sh -c` takes, and so is a `-c` script.
pub(super) fn is_one_value(arg: &str, script: bool) -> bool {
    if !script && is_attached_user(arg) {
        return true;
    }
    let mut rest = arg;
    while let Some(i) = rest.find(['=', ':']) {
        let name = &rest[..i];
        if name.contains(char::is_whitespace) {
            return false;
        }
        let value = &rest[i + 1..];
        match &rest[i..=i] {
            ":" => return value.starts_with(' ') || is_secret(name),
            _ if !script && is_secret(name) => return true,
            _ if !script && is_user_flag(name) && is_attached_user(rest) => return true,
            _ => rest = value,
        }
    }
    false
}

/// A second pass over a command line that ignores quotes, for lines whose quotes a shell would
/// pair differently than they look: a word ending in a credential flag masks the word after it,
/// and a credential name followed by `=` or `:` masks the rest of its word, or the next word when
/// nothing follows. It can mask a word more than needed, never less, and keeps every separator.
pub(super) fn sweep(line: &str, masked: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(line.len());
    let mut hide_next = false;
    let mut rest = line;
    while !rest.is_empty() {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, tail) = rest.split_at(end);
        let gap_end = tail
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(tail.len());
        let (gap, next) = tail.split_at(gap_end);
        rest = next;
        if word == "\\" {
            out.push_str(word);
            out.push_str(gap);
            continue;
        }
        let hide = std::mem::take(&mut hide_next);
        if hide && !word.is_empty() && !word.starts_with("--") && !word.starts_with(MASK) {
            masked.push("a value after a credential".to_owned());
            out.push_str(MASK);
        } else if let Some((at, _)) = secret_separator(word) {
            let value = word[at + 1..].trim_matches(['\'', '"', ',', '}', ')']);
            if value.is_empty() {
                hide_next = true;
                out.push_str(word);
            } else if value.starts_with(MASK) {
                out.push_str(word);
            } else {
                masked.push("a value after a credential".to_owned());
                out.push_str(&word[..=at]);
                out.push_str(MASK);
            }
        } else {
            let unquoted: String = word.chars().filter(|c| !matches!(c, '\'' | '"')).collect();
            let last = unquoted
                .rsplit(['(', '{', ',', '='])
                .next()
                .unwrap_or_default();
            hide_next = last.starts_with('-') && is_secret(last);
            out.push_str(word);
        }
        out.push_str(gap);
    }
    out
}

/// Whether a quote in `line` never closes, reading it as sh does.
pub(super) fn unclosed_quote(line: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    for c in line.chars() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => escaped = true,
            Some(_) => {}
            None if c == '\\' => escaped = true,
            None if c == '"' || c == '\'' => quote = Some(c),
            None => {}
        }
    }
    quote.is_some()
}

/// The first `=` or `:` in `word` that follows a credential name, quotes ignored, as in
/// `"key":` or `{'token'=`, with that name.
pub(super) fn secret_separator(word: &str) -> Option<(usize, String)> {
    word.char_indices()
        .filter(|&(_, c)| c == '=' || c == ':')
        .find_map(|(i, _)| {
            let before: String = word[..i]
                .chars()
                .filter(|c| !matches!(c, '\'' | '"'))
                .collect();
            let name = before.rsplit(['(', '{', ',', '=', ':']).next()?;
            (!name.is_empty() && is_secret(name)).then(|| (i, name.to_owned()))
        })
}

/// Splits a shell command line at whitespace outside quotes, returning what comes before the
/// first word and each word with the whitespace after it, so joining them back gives the line
/// byte for byte. Quotes stay in the words, so a quoted value is one word and the flag before it
/// masks all of it. A backslash outside single quotes escapes the next character, as in sh, and
/// one that ends a line belongs to the whitespace, since it only joins two lines. A
/// quote that never closes is not one the shell would read, so it counts as an ordinary
/// character and what follows it is split again, where later quotes still group.
pub(super) fn shell_words(line: &str) -> (String, Vec<(String, String)>) {
    let body = line.trim_start();
    let lead = line[..line.len() - body.len()].to_owned();
    let mut words: Vec<(String, String)> = Vec::new();
    let (mut word, mut gap) = (String::new(), String::new());
    let mut quote: Option<(char, usize)> = None;
    let mut escaped = false;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if std::mem::take(&mut escaped) {
            word.push(c);
            continue;
        }
        match quote {
            Some((q, _)) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    escaped = true;
                }
                word.push(c);
            }
            None if c == '\\' && chars.peek() == Some(&'\n') => {
                gap.push(c);
                gap.extend(chars.next());
            }
            None if c.is_whitespace() => gap.push(c),
            None => {
                if !gap.is_empty() {
                    words.push((std::mem::take(&mut word), std::mem::take(&mut gap)));
                }
                match c {
                    '\\' => escaped = true,
                    '"' | '\'' => quote = Some((c, word.len())),
                    _ => {}
                }
                word.push(c);
            }
        }
    }
    if let Some((_, at)) = quote {
        let rest = word.split_off(at + 1);
        let (inner_lead, inner) = shell_words(&rest);
        let mut inner = inner.into_iter();
        match (inner_lead.is_empty(), inner.next()) {
            (true, Some((first, first_gap))) => {
                word.push_str(&first);
                words.push((word, first_gap));
            }
            (_, first) => {
                words.push((word, inner_lead));
                words.extend(first);
            }
        }
        words.extend(inner);
        return (lead, words);
    }
    if !word.is_empty() || !gap.is_empty() {
        words.push((word, gap));
    }
    (lead, words)
}
