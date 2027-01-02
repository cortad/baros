//! The delta form of a chunk: its bytes XORed with the bytes at the same offset in the previous
//! version of its file, split into four byte planes by file offset modulo 4, each plane compressed
//! on its own. In little-endian fp32 the sign and exponent sit in byte 3 of every value, and in
//! 16-bit floats in bytes 1 and 3. Those bytes rarely change from one checkpoint to the next, so
//! their planes of the XOR are mostly zero and compress well even when every weight moved.
//!
//! A frame is what the store keeps in place of the chunk. It names the file it was made against,
//! so decoding one needs that file's bytes; the store checks the result against the chunk's id.

use anyhow::{Context, Result, bail, ensure};

use crate::chunk;
use crate::id::Id;
use crate::object::Kind;

const MAGIC: &[u8; 8] = b"delta 1\n";
const PLANES: usize = 4;
const LEVEL: i32 = 3;

/// Magic, base kind, base id, offset, base length, chunk length and one length per plane.
pub const HEADER_LEN: usize = MAGIC.len() + 1 + 32 + 8 + 4 + 4 + 4 * PLANES;

/// The bytes a delta was made against: `len` bytes at `offset` in the file whose content is
/// `id`. They run short of the chunk when the previous version ended inside it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Base {
    pub kind: Kind,
    pub id: Id,
    pub offset: u64,
    pub len: usize,
}

/// A parsed frame, borrowing its compressed planes.
#[derive(Debug)]
pub struct Frame<'a> {
    pub base: Base,
    /// The length of the chunk the frame decodes to.
    pub len: usize,
    planes: [&'a [u8]; PLANES],
}

/// Encodes `chunk` against `base_bytes`, the `base.len` bytes of its base.
pub fn encode(chunk: &[u8], base: &Base, base_bytes: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        base_bytes.len() == base.len && base.len <= chunk.len() && chunk.len() <= chunk::MAX_SIZE,
        "a delta base must lie within the chunk's length"
    );
    let mut xor = chunk.to_vec();
    for (x, b) in xor.iter_mut().zip(base_bytes) {
        *x ^= b;
    }
    let mut planes: [Vec<u8>; PLANES] = Default::default();
    for (p, plane) in planes.iter_mut().enumerate() {
        let first = first_in_plane(base.offset, p);
        plane.extend(xor.iter().skip(first).step_by(PLANES));
    }
    let mut out = Vec::with_capacity(HEADER_LEN + chunk.len() / 2);
    out.extend_from_slice(MAGIC);
    out.push(match base.kind {
        Kind::Blob => b'b',
        Kind::List => b'l',
        Kind::Tree => bail!("a delta base is a file"),
    });
    out.extend_from_slice(base.id.as_bytes());
    out.extend_from_slice(&base.offset.to_le_bytes());
    out.extend_from_slice(&u32::try_from(base.len)?.to_le_bytes());
    out.extend_from_slice(&u32::try_from(chunk.len())?.to_le_bytes());
    let packed = planes
        .iter()
        .map(|plane| zstd::bulk::compress(plane, LEVEL))
        .collect::<std::io::Result<Vec<_>>>()
        .context("cannot compress a delta")?;
    for plane in &packed {
        out.extend_from_slice(&u32::try_from(plane.len())?.to_le_bytes());
    }
    for plane in &packed {
        out.extend_from_slice(plane);
    }
    Ok(out)
}

/// The base a frame was made against and the length of the chunk it decodes to, read from the
/// start of the frame alone, with the same checks [`Frame::parse`] makes of those fields.
pub fn header(bytes: &[u8]) -> Result<(Base, usize)> {
    let mut rest = bytes;
    fields(&mut rest)
}

fn fields(rest: &mut &[u8]) -> Result<(Base, usize)> {
    let bytes = *rest;
    *rest = bytes
        .strip_prefix(MAGIC)
        .context("not a delta: no delta header")?;
    let kind = match take::<1>(rest)? {
        [b'b'] => Kind::Blob,
        [b'l'] => Kind::List,
        _ => bail!("a delta names a base of unknown kind"),
    };
    let id = Id::from_bytes(take(rest)?);
    let offset = u64::from_le_bytes(take(rest)?);
    let base_len = u32::from_le_bytes(take(rest)?) as usize;
    let len = u32::from_le_bytes(take(rest)?) as usize;
    if len == 0 || len > chunk::MAX_SIZE || base_len == 0 || base_len > len {
        bail!("a delta gives a chunk of {len} bytes against {base_len} bytes of base");
    }
    offset
        .checked_add(base_len as u64)
        .context("a delta's base ends past the largest file")?;
    let base = Base {
        kind,
        id,
        offset,
        len: base_len,
    };
    Ok((base, len))
}

impl<'a> Frame<'a> {
    /// Reads a frame's header and finds its planes, refusing any field the encoder never
    /// writes. Nothing is decompressed yet.
    pub fn parse(bytes: &'a [u8]) -> Result<Frame<'a>> {
        let mut rest = bytes;
        let (base, len) = fields(&mut rest)?;
        let mut sizes = [0; PLANES];
        for size in &mut sizes {
            *size = u32::from_le_bytes(take(&mut rest)?) as usize;
        }
        let mut planes = [&[][..]; PLANES];
        for (plane, size) in planes.iter_mut().zip(sizes) {
            ensure!(size <= rest.len(), "a delta is shorter than its planes");
            (*plane, rest) = rest.split_at(size);
        }
        ensure!(rest.is_empty(), "a delta has bytes after its planes");
        Ok(Frame { base, len, planes })
    }

    /// Decodes the chunk into `out`, given the `base.len` bytes of the base.
    pub fn apply(&self, base_bytes: &[u8], out: &mut Vec<u8>) -> Result<()> {
        ensure!(
            base_bytes.len() == self.base.len,
            "a delta's base is {} bytes, not {}",
            base_bytes.len(),
            self.base.len
        );
        out.clear();
        out.resize(self.len, 0);
        for (p, packed) in self.planes.iter().enumerate() {
            let first = first_in_plane(self.base.offset, p);
            let expect = self.len.saturating_sub(first).div_ceil(PLANES);
            let plane = zstd::bulk::decompress(packed, expect)
                .context("a delta plane does not decompress")?;
            ensure!(
                plane.len() == expect,
                "a delta plane holds {} bytes, not {expect}",
                plane.len()
            );
            for (slot, byte) in out.iter_mut().skip(first).step_by(PLANES).zip(plane) {
                *slot = byte;
            }
        }
        for (x, b) in out.iter_mut().zip(base_bytes) {
            *x ^= b;
        }
        Ok(())
    }
}

/// The index in a chunk at `offset` of its first byte whose file offset falls in plane `p`.
fn first_in_plane(offset: u64, p: usize) -> usize {
    (p + PLANES - (offset % PLANES as u64) as usize) % PLANES
}

fn take<const N: usize>(rest: &mut &[u8]) -> Result<[u8; N]> {
    let (head, tail) = rest
        .split_first_chunk::<N>()
        .context("a delta header is cut short")?;
    *rest = tail;
    Ok(*head)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weights(n: usize, seed: u32, drift: f32) -> Vec<u8> {
        (0..n)
            .flat_map(|i| {
                let x = (i as f32 * 0.618 + seed as f32).sin() * 0.05;
                (x + drift * (i as f32 * 1.7).cos() * 1e-3).to_le_bytes()
            })
            .collect()
    }

    fn base(offset: u64, len: usize) -> Base {
        Base {
            kind: Kind::List,
            id: Id::of(b"previous version"),
            offset,
            len,
        }
    }

    fn decode(frame: &[u8], base_bytes: &[u8]) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        Frame::parse(frame)?.apply(base_bytes, &mut out)?;
        Ok(out)
    }

    #[test]
    fn round_trips_at_every_alignment_and_base_length() {
        let old = weights(70_000, 1, 0.0);
        let new = weights(70_000, 1, 1.0);
        for offset in [0, 1, 2, 3, 4096 + 7] {
            for len in [1, 3, 1000, new.len()] {
                let b = base(offset, len);
                let frame = encode(&new, &b, &old[..len]).unwrap();
                assert_eq!(Frame::parse(&frame).unwrap().base, b);
                assert_eq!(decode(&frame, &old[..len]).unwrap(), new, "{offset} {len}");
            }
        }
        let tiny = encode(b"ab", &base(5, 1), b"x").unwrap();
        assert_eq!(decode(&tiny, b"x").unwrap(), b"ab");
    }

    #[test]
    fn small_changes_to_floats_encode_smaller_than_the_chunk() {
        let old = weights(250_000, 2, 0.0);
        let new = weights(250_000, 2, 1.0);
        let frame = encode(&new, &base(0, old.len()), &old).unwrap();
        assert!(
            frame.len() < new.len() / 4 * 3,
            "{} of {}",
            frame.len(),
            new.len()
        );
    }

    #[test]
    fn malformed_frames_are_refused() {
        let old = weights(4000, 3, 0.0);
        let new = weights(4000, 3, 1.0);
        let good = encode(&new, &base(8, old.len()), &old).unwrap();
        let field = |at: usize, bytes: &[u8]| {
            let mut bad = good.clone();
            bad[at..at + bytes.len()].copy_from_slice(bytes);
            bad
        };
        let lengths = MAGIC.len() + 1 + 32;
        let cases = [
            field(0, b"delta 2\n"),
            field(MAGIC.len(), b"t"),
            field(lengths, &u64::MAX.to_le_bytes()),
            field(lengths + 8, &0u32.to_le_bytes()),
            field(lengths + 8, &(new.len() as u32 + 1).to_le_bytes()),
            field(lengths + 12, &(chunk::MAX_SIZE as u32 + 1).to_le_bytes()),
            field(HEADER_LEN - 4, &u32::MAX.to_le_bytes()),
            good[..HEADER_LEN - 1].to_vec(),
            good[..good.len() - 1].to_vec(),
            [&good[..], b"\0"].concat(),
        ];
        for (i, bad) in cases.iter().enumerate() {
            assert!(decode(bad, &old).is_err(), "case {i}");
        }
        assert!(decode(&good, &old[1..]).is_err());
    }

    #[test]
    fn a_plane_that_decompresses_to_the_wrong_length_is_refused() {
        let old = weights(1000, 4, 0.0);
        let new = weights(1000, 4, 1.0);
        let mut frame = encode(&new, &base(0, old.len()), &old).unwrap();
        let longer = zstd::bulk::compress(&[0; 1001], LEVEL).unwrap();
        let sizes = HEADER_LEN - 4 * PLANES;
        let first = u32::from_le_bytes(frame[sizes..sizes + 4].try_into().unwrap()) as usize;
        frame.splice(HEADER_LEN..HEADER_LEN + first, longer.iter().copied());
        frame[sizes..sizes + 4].copy_from_slice(&(longer.len() as u32).to_le_bytes());
        let refused = decode(&frame, &old).unwrap_err();
        assert!(format!("{refused:#}").contains("plane"), "{refused:#}");
    }
}
