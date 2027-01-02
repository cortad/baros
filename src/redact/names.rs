//! Which names say they hold a credential.

use super::MASK;

/// A word of a name that ends with one of these marks the name as holding a credential, as
/// `hftoken` and `PGPASSWORD` do.
const SECRET_WORDS: [&str; 10] = [
    "token",
    "secret",
    "password",
    "passwd",
    "passphrase",
    "credential",
    "credentials",
    "authorization",
    "signature",
    "cookie",
];

/// Words too short to match as the end of another, since `monkey`, `hotkey` and `turkey` end
/// in `key`: a word of a name that is one of these marks it as holding a credential.
const WHOLE_WORDS: [&str; 9] = [
    "key",
    "auth",
    "sig",
    "apikey",
    "accesskey",
    "secretkey",
    "privatekey",
    "passkey",
    "oauth",
];

/// Short words that mark a credential only as the last word of a name, so that `DB_PASS`,
/// `MYSQL_PWD` and `GITHUB_PAT` do and `pass_at_k` does not.
const LAST_WORDS: [&str; 3] = ["pass", "pwd", "pat"];

/// A last word that says the name describes a credential without holding one: where it is
/// kept, how it is counted or cached.
const QUALIFIERS: [&str; 12] = [
    "id", "ids", "file", "path", "dir", "cache", "heads", "len", "length", "limit", "size", "count",
];

/// Whether a name says it holds a credential: one of its words, split at punctuation and at
/// case changes and without trailing digits, ends with one of [`SECRET_WORDS`], is one of
/// [`WHOLE_WORDS`], or is the last word and one of [`LAST_WORDS`], and its last word is not one
/// of the [`QUALIFIERS`]. `HF_TOKEN_2`, `apiKey`, `API_KEY2`, `--auth-header`, `PGPASSWORD`
/// and `DB_PASS` do; `max_tokens`, `tokenizer`, `pad_token_id`, `num_key_value_heads`,
/// `--no-token-cache`, `--monkey` and `author` do not.
pub(super) fn is_secret(name: &str) -> bool {
    let mut words = vec![String::new()];
    let mut lower_before = false;
    for c in name.chars() {
        let starts_word = !c.is_ascii_alphanumeric() || (c.is_ascii_uppercase() && lower_before);
        if starts_word {
            words.push(String::new());
        }
        lower_before = c.is_ascii_lowercase() || c.is_ascii_digit();
        if let (true, Some(word)) = (c.is_ascii_alphanumeric(), words.last_mut()) {
            word.push(c.to_ascii_lowercase());
        }
    }
    let words: Vec<&str> = words
        .iter()
        .map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit()))
        .filter(|w| !w.is_empty())
        .collect();
    let Some(last) = words.last() else {
        return false;
    };
    !QUALIFIERS.contains(last)
        && (LAST_WORDS.contains(last)
            || words.iter().any(|word| {
                WHOLE_WORDS.contains(word)
                    || SECRET_WORDS.iter().any(|secret| word.ends_with(secret))
            }))
}

/// The part of a name worth printing: what follows the last `?`, `&`, `;`, `/` or quote, so a
/// name found inside a URL or a quoted string never brings a neighbouring value with it.
pub(super) fn shown(name: &str) -> String {
    name.rsplit(['?', '&', ';', '/', '"', '\''])
        .find(|part| !part.is_empty())
        .unwrap_or(name)
        .to_owned()
}

/// A `name=value` or `name: value` whose name says it holds a credential, with the value
/// masked. The value of a flag is checked the same way, so `--header=Authorization: Bearer x`
/// and `--env=HF_TOKEN=x` lose theirs too. None when there is nothing to mask.
pub(super) fn redact_assignment(arg: &str, masked: &mut Vec<String>) -> Option<String> {
    let (name, rest) = arg.split_at(arg.find(['=', ':'])?);
    let (separator, value) = rest.split_at(1);
    let key = name.rsplit(char::is_whitespace).next().unwrap_or(name);
    if is_secret(key) {
        masked.push(shown(key));
        return Some(format!("{name}{separator}{MASK}"));
    }
    redact_assignment(value, masked).map(|inner| format!("{name}{separator}{inner}"))
}
