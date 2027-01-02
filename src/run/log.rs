//! A run's log: what its command printed, stored with the record and printed back by
//! `baros show <run> --log`.

use std::fs::File;
use std::io::{self, BufWriter, IsTerminal, Read, Write};
use std::path::Path;

use anyhow::{Result, bail};

use crate::chunk;
use crate::history::chunks;
use crate::object::{FileRef, Run};
use crate::redact::Redacted;
use crate::remote;
use crate::repo::Repo;
use crate::snapshot::{Leaf, Snapshot};

/// How much of the log is masked at once.
const PIECE: usize = 64 * 1024;

/// Stores the log at `raw` with values shaped like access tokens masked, or nothing when the
/// command printed nothing. Bytes that are not UTF-8 are stored as U+FFFD, since a token next
/// to them would otherwise go unchecked.
pub fn store(repo: &Repo, raw: &Path, redacted: &mut Redacted) -> Result<Option<FileRef>> {
    if raw.metadata()?.len() == 0 {
        return Ok(None);
    }
    let masked_path = raw.with_extension("masked");
    let mut masked = BufWriter::new(File::create(&masked_path)?);
    let mut pieces = Pieces {
        reader: File::open(raw)?,
        buf: Vec::with_capacity(2 * PIECE),
        ended: false,
    };
    while let Some(piece) = pieces.next()? {
        let kept = redacted.message(&String::from_utf8_lossy(&piece));
        masked.write_all(kept.as_bytes())?;
    }
    masked.flush()?;
    drop(masked);
    let stored = chunk::digest(File::open(&masked_path)?, |id, bytes| {
        repo.store.insert(id, bytes)
    })?;
    Ok(Some(stored))
}

/// The log in pieces of about [`PIECE`] bytes, each cut after whitespace, which no token
/// holds, or failing that at a character boundary.
struct Pieces<R> {
    reader: R,
    buf: Vec<u8>,
    ended: bool,
}

impl<R: Read> Pieces<R> {
    fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        // One byte past the piece tells whether a character continues across the cut.
        while !self.ended && self.buf.len() <= PIECE {
            let start = self.buf.len();
            self.buf.resize(start + PIECE, 0);
            let n = loop {
                match self.reader.read(&mut self.buf[start..]) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    read => break read?,
                }
            };
            self.buf.truncate(start + n);
            self.ended = n == 0;
        }
        if self.buf.is_empty() {
            return Ok(None);
        }
        let mut cut = self.buf.len();
        if !self.ended {
            cut = match self.buf[..PIECE].iter().rposition(u8::is_ascii_whitespace) {
                Some(space) => space + 1,
                None => (1..=PIECE)
                    .rev()
                    .find(|&i| self.buf[i] & 0xC0 != 0x80)
                    .unwrap_or(PIECE),
            };
        }
        Ok(Some(self.buf.drain(..cut).collect()))
    }
}

/// Prints `run`'s log, downloading it first when a fetch left it on a remote. On a terminal,
/// control characters other than newlines and tabs are shown as U+FFFD and carriage returns as
/// newlines, since the log may come from another writer; elsewhere the bytes go out as stored.
pub fn print(repo: &Repo, run: &Run) -> Result<()> {
    let Some(log) = run.log else {
        bail!(
            "run {} has no log: its command printed nothing, or it ran before baros kept logs",
            run.id
        );
    };
    let wanted = Snapshot::from([(
        format!("the log of run {}", run.id),
        Leaf {
            content: log,
            exec: false,
        },
    )]);
    remote::fill(repo, &wanted)?;
    let terminal = io::stdout().is_terminal();
    let mut out = io::stdout().lock();
    let (mut buf, mut carry) = (Vec::new(), Vec::new());
    for (id, _) in chunks(repo, &log)? {
        repo.store.read_into(&id, &mut buf)?;
        if !terminal {
            out.write_all(&buf)?;
            continue;
        }
        carry.extend_from_slice(&buf);
        let whole = match std::str::from_utf8(&carry) {
            Ok(_) => carry.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => carry.len(),
        };
        out.write_all(shown(&String::from_utf8_lossy(&carry[..whole])).as_bytes())?;
        carry.drain(..whole);
    }
    if !carry.is_empty() {
        out.write_all(shown(&String::from_utf8_lossy(&carry)).as_bytes())?;
    }
    out.flush()?;
    Ok(())
}

fn shown(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\r' => '\n',
            '\n' | '\t' => c,
            c if c.is_control() => char::REPLACEMENT_CHARACTER,
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redact;

    fn masked(text: &[u8]) -> String {
        let mut pieces = Pieces {
            reader: text,
            buf: Vec::new(),
            ended: false,
        };
        let mut redacted = redact::redact(&[], Vec::new());
        let mut out = String::new();
        while let Some(piece) = pieces.next().unwrap() {
            let piece = String::from_utf8(piece).expect("a piece ends on a character boundary");
            out.push_str(&redacted.message(&piece));
        }
        out
    }

    #[test]
    fn a_token_across_a_piece_boundary_is_masked() {
        let token = format!("hf_{}", "c".repeat(34));
        let lead = "é".repeat(PIECE / 2 - 10);
        let text = format!("{lead} {token}\nend");
        assert_eq!(masked(text.as_bytes()), format!("{lead} ***\nend"));
    }

    #[test]
    fn text_without_spaces_is_cut_between_characters() {
        let text = "é".repeat(PIECE + 3);
        assert_eq!(masked(text.as_bytes()), text);
    }
}
