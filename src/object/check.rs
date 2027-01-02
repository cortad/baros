//! Checks on names and text that arrive from other writers through a remote.

use anyhow::{Result, bail};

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
    if let Some(why) = unsafe_because(name) {
        bail!("unsafe path component {name:?}: {why}");
    }
    Ok(())
}

fn unsafe_because(name: &str) -> Option<&'static str> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        Some("a name cannot be empty, . or .., or hold / or \\")
    } else if name.len() > 255 {
        Some("it is longer than 255 bytes, the most Linux allows in a name")
    } else if name.chars().any(char::is_control) {
        Some("it holds a control character")
    } else if name.starts_with(TEMP_PREFIX) {
        Some("baros gives names like it to its temporary files")
    } else if is_reserved(name) {
        Some("it opens .git or .baros on some disks")
    } else {
        None
    }
}

/// Code points HFS+ drops when it compares names, so that `.g\u{200c}it` opens `.git`.
const HFS_IGNORED: [char; 16] = [
    '\u{200c}', '\u{200d}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}',
    '\u{202e}', '\u{206a}', '\u{206b}', '\u{206c}', '\u{206d}', '\u{206e}', '\u{206f}', '\u{feff}',
];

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
