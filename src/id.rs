use std::fmt;
use std::io;

/// The BLAKE3 digest that names a stored object.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id([u8; 32]);

impl Id {
    pub const HEX_LEN: usize = 64;

    pub fn of(bytes: &[u8]) -> Id {
        Id(*blake3::hash(bytes).as_bytes())
    }

    /// The id of everything `reader` yields, hashed as it is read.
    pub fn of_reader(reader: impl io::Read) -> io::Result<Id> {
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(reader)?;
        Ok(Id(*hasher.finalize().as_bytes()))
    }

    pub fn parse(hex: &str) -> Option<Id> {
        if hex.len() != Self::HEX_LEN {
            return None;
        }
        let mut bytes = [0u8; 32];
        for (byte, pair) in bytes.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
            *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
        }
        Some(Id(bytes))
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Id {
        Id(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn short(&self) -> String {
        self.to_string()[..10].to_owned()
    }
}

fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut hex = [0u8; Self::HEX_LEN];
        for (pair, byte) in hex.as_chunks_mut::<2>().0.iter_mut().zip(self.0) {
            *pair = [
                DIGITS[usize::from(byte >> 4)],
                DIGITS[usize::from(byte & 15)],
            ];
        }
        f.pad(std::str::from_utf8(&hex).map_err(|_| fmt::Error)?)
    }
}

impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Id({})", self.short())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let id = Id::of(b"weights");
        assert_eq!(Id::parse(&id.to_string()), Some(id));
        assert_eq!(id.to_string(), blake3::hash(b"weights").to_hex().as_str());
        assert_eq!(Id::of_reader(&b"weights"[..]).unwrap(), id);
    }

    #[test]
    fn rejects_malformed_hex() {
        assert_eq!(Id::parse("abc"), None);
        assert_eq!(Id::parse(&"G".repeat(64)), None);
        assert_eq!(Id::parse(&"A".repeat(64)), None);
    }
}
