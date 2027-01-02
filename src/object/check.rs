//! Checks on names and text that arrive from other writers through a remote.

use anyhow::{Result, bail};

use crate::fs::TEMP_PREFIX;

/// Text that ends up on terminals: control characters other than tabs, and line breaks where
/// `multiline` allows them, are refused, since an escape sequence from another writer could
/// rewrite the screen or set the clipboard. So are the characters that reorder what follows
/// them, and in a single line the invisible ones, which make one name read as another.
pub fn check_text(text: &str, multiline: bool) -> Result<()> {
    if let Some(c) = text
        .chars()
        .find(|&c| c.is_control() && c != '\t' && !(multiline && c == '\n'))
    {
        bail!("text holds the control character {c:?}");
    }
    let hidden = |c: char| is_bidi_control(c) || (!multiline && is_invisible(c));
    if let Some(c) = text.chars().find(|&c| hidden(c)) {
        bail!("text holds the invisible character {c:?}");
    }
    Ok(())
}

/// The explicit direction embeddings, overrides and isolates, which make text display in an
/// order other than the one it is read in.
pub fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Zero-width characters with no use in a name: the space, the word joiner and the byte order
/// mark. The joiners and direction marks some scripts need are allowed.
pub fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}' | '\u{2060}' | '\u{feff}')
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
        || name
            .chars()
            .any(|c| c.is_control() || is_bidi_control(c) || is_invisible(c))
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
