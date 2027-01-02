//! Checks on names and text that arrive from other writers through a remote.

use anyhow::{Result, bail};
use unicode_normalization::UnicodeNormalization;

use crate::fs::TEMP_PREFIX;

/// Text that ends up on terminals: control characters other than tabs, and line breaks where
/// `multiline` allows them, are refused, since an escape sequence from another writer could
/// rewrite the screen or set the clipboard.
pub fn check_text(text: &str, multiline: bool) -> Result<()> {
    if let Some(c) = text
        .chars()
        .find(|&c| c.is_control() && c != '\t' && !(multiline && c == '\n'))
    {
        bail!("text holds the control character {c:?}");
    }
    Ok(())
}

/// A run id: lowercase letters and digits, as [`crate::run`] makes them.
pub fn check_run_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 32
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        bail!("malformed run id {id:?}");
    }
    Ok(())
}

pub fn check_metric_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./:".contains(&b));
    if !ok {
        bail!("metric names are letters, digits and _ - . / : (got {name:?})");
    }
    Ok(())
}

/// A file or directory name that is safe to create inside a working tree.
pub fn check_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name.len() > 255
        || name == "."
        || name == ".."
        || name.starts_with(TEMP_PREFIX)
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
        || is_reserved(name);
    if bad {
        bail!("unsafe path component {name:?}");
    }
    Ok(())
}

/// Code points HFS+ drops when it compares names, so that `.g\u{200c}it` opens `.git`.
const HFS_IGNORED: [char; 16] = [
    '\u{200c}', '\u{200d}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}',
    '\u{202e}', '\u{206a}', '\u{206b}', '\u{206c}', '\u{206d}', '\u{206e}', '\u{206f}', '\u{feff}',
];

/// The form two names share when a disk that ignores case and Unicode normalization, as macOS
/// does by default, takes them for one file: `Config.yaml` and `config.yaml`, or `café` composed
/// and decomposed.
pub fn fold(name: &str) -> String {
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    name.nfd()
        .filter(|c| !HFS_IGNORED.contains(c))
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .nfd()
        .collect()
}

/// Whether a name opens `.git` or `.baros` on some filesystem: case-insensitive volumes, which
/// also fold the long s to `s`, the code points HFS+ ignores, and the trailing dots and spaces
/// Windows strips all count.
fn is_reserved(name: &str) -> bool {
    let folded: String = name
        .chars()
        .filter(|c| !HFS_IGNORED.contains(c))
        .map(|c| match c {
            '\u{17f}' => 's',
            '\u{212a}' => 'k',
            c => c,
        })
        .collect();
    let folded = folded.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    folded == ".git" || folded == ".baros"
}
