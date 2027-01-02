use std::io::{self, Read};

use anyhow::{Result, bail};

use crate::id::Id;
use crate::object::{FileRef, Kind, List, MAX_OBJECT, MAX_REPEATS};

pub const MIN_SIZE: usize = 256 * 1024;
pub const AVG_SIZE: usize = 1024 * 1024;
pub const MAX_SIZE: usize = 4 * 1024 * 1024;

/// Content-defined chunking with a gear hash, after FastCDC. A boundary falls where the top bits
/// of a hash over the last 64 bytes are zero, so inserting or removing bytes moves only the
/// boundaries near the edit and the rest of a file splits into the same chunks as before. The
/// stricter mask before the average size and the looser one after it keep sizes close to the
/// average. These constants decide every chunk id, so they are part of the storage format.
const GEAR: [u64; 256] = gear_table();
const MASK_BEFORE_AVG: u64 = top_bits(AVG_SIZE.trailing_zeros() + 2);
const MASK_AFTER_AVG: u64 = top_bits(AVG_SIZE.trailing_zeros() - 2);

const fn top_bits(n: u32) -> u64 {
    !0 << (64 - n)
}

const fn gear_table() -> [u64; 256] {
    let mut table = [0; 256];
    let mut state: u64 = 0x6261_726f_7320_6765;
    let mut i = 0;
    while i < table.len() {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        table[i] = z ^ (z >> 31);
        i += 1;
    }
    table
}

/// Length of the first chunk of `data`. Unless `data` is the end of the input it must hold at
/// least `MAX_SIZE` bytes, so that the boundary does not depend on how the input was read.
pub fn cut(data: &[u8]) -> usize {
    if data.len() <= MIN_SIZE {
        return data.len();
    }
    let end = data.len().min(MAX_SIZE);
    let avg = end.min(AVG_SIZE);
    let mut hash: u64 = 0;
    for (i, &byte) in data[..avg].iter().enumerate().skip(MIN_SIZE) {
        hash = (hash << 1).wrapping_add(GEAR[byte as usize]);
        if hash & MASK_BEFORE_AVG == 0 {
            return i + 1;
        }
    }
    for (i, &byte) in data[..end].iter().enumerate().skip(avg) {
        hash = (hash << 1).wrapping_add(GEAR[byte as usize]);
        if hash & MASK_AFTER_AVG == 0 {
            return i + 1;
        }
    }
    end
}

/// Splits everything `reader` yields into chunks, handing each to `sink` in order. An empty input
/// yields one empty chunk, so every file has content to point at.
pub fn split(mut reader: impl Read, mut sink: impl FnMut(&[u8]) -> Result<()>) -> Result<u64> {
    let mut buf = vec![0u8; 2 * MAX_SIZE];
    let (mut len, mut total, mut eof) = (0, 0u64, false);
    loop {
        while !eof && len < MAX_SIZE {
            match reader.read(&mut buf[len..]) {
                Ok(0) => eof = true,
                Ok(n) => len += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        if len == 0 {
            break;
        }
        let n = cut(&buf[..len]);
        sink(&buf[..n])?;
        total += n as u64;
        buf.copy_within(n..len, 0);
        len -= n;
    }
    if total == 0 {
        sink(&[])?;
    }
    Ok(total)
}

/// Chunks `reader` and hands every object it produces to `put`: each chunk, then the list of
/// chunks when there is more than one. A single chunk is the file's content on its own. A file
/// whose list would pass [`MAX_OBJECT`], several hundred GiB, or repeat a chunk more than
/// [`MAX_REPEATS`] times is refused, since no remote or checkout would take the list back.
pub fn digest(reader: impl Read, mut put: impl FnMut(&Id, &[u8]) -> Result<()>) -> Result<FileRef> {
    digest_at(reader, |id, bytes, _| put(id, bytes))
}

/// Like [`digest`], also handing `put` the offset in the file of each chunk, and `None` with the
/// list.
pub fn digest_at(
    reader: impl Read,
    mut put: impl FnMut(&Id, &[u8], Option<u64>) -> Result<()>,
) -> Result<FileRef> {
    let mut chunks = Vec::new();
    let mut at = 0;
    let size = split(reader, |chunk| {
        let id = Id::of(chunk);
        put(&id, chunk, Some(at))?;
        at += chunk.len() as u64;
        chunks.push((id, chunk.len() as u64));
        Ok(())
    })?;
    if let [(id, _)] = chunks[..] {
        return Ok(FileRef {
            kind: Kind::Blob,
            id,
            size,
        });
    }
    let list = List { chunks };
    if list.check_repeats().is_err() {
        bail!(
            "a file of {} GiB repeats one chunk more than {MAX_REPEATS} times; split it into parts",
            size >> 30
        );
    }
    let list = list.encode();
    if list.len() as u64 > MAX_OBJECT {
        bail!(
            "a file of {} GiB needs a chunk list larger than an object can be; split it into parts",
            size >> 30
        );
    }
    let id = Id::of(&list);
    put(&id, &list, None)?;
    Ok(FileRef {
        kind: Kind::List,
        id,
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect()
    }

    fn lengths(data: &[u8]) -> Vec<usize> {
        let mut out = Vec::new();
        split(data, |chunk| {
            out.push(chunk.len());
            Ok(())
        })
        .unwrap();
        out
    }

    #[test]
    #[cfg_attr(miri, ignore = "tens of MiB of input take hours under Miri")]
    fn chunk_sizes_stay_within_bounds() {
        let data = noise(64 * 1024 * 1024, 7);
        let sizes = lengths(&data);
        assert_eq!(sizes.iter().sum::<usize>(), data.len());
        let (last, rest) = sizes.split_last().unwrap();
        assert!(rest.iter().all(|&n| (MIN_SIZE..=MAX_SIZE).contains(&n)));
        assert!(*last <= MAX_SIZE);
        let mean = data.len() / sizes.len();
        assert!(
            (AVG_SIZE / 2..AVG_SIZE * 2).contains(&mean),
            "mean chunk {mean}"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tens of MiB of input take hours under Miri")]
    fn an_insertion_moves_only_nearby_boundaries() {
        let before = noise(32 * 1024 * 1024, 11);
        let mut after = before.clone();
        after.splice(5_000_000..5_000_000, noise(1000, 3));
        let ids = |data: &[u8]| {
            let mut ids = Vec::new();
            digest(data, |id, _| {
                ids.push(*id);
                Ok(())
            })
            .unwrap();
            ids
        };
        let (old, new) = (ids(&before), ids(&after));
        let shared = new.iter().filter(|id| old.contains(id)).count();
        assert!(
            shared + 3 >= old.len(),
            "{shared} of {} chunks shared",
            old.len()
        );
    }

    #[test]
    fn small_and_empty_files_are_one_chunk() {
        let small = digest(&b"lr: 3e-4\n"[..], |_, _| Ok(())).unwrap();
        assert_eq!(
            (small.kind, small.id, small.size),
            (Kind::Blob, Id::of(b"lr: 3e-4\n"), 9)
        );
        let empty = digest(&b""[..], |_, _| Ok(())).unwrap();
        assert_eq!(
            (empty.kind, empty.id, empty.size),
            (Kind::Blob, Id::of(b""), 0)
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tens of MiB of input take hours under Miri")]
    fn boundaries_do_not_depend_on_read_sizes() {
        struct Trickle<'a>(&'a [u8]);
        impl Read for Trickle<'_> {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let n = out.len().min(self.0.len()).min(70_001);
                out[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let data = noise(12 * 1024 * 1024, 5);
        let mut trickled = Vec::new();
        split(Trickle(&data), |chunk| {
            trickled.push(chunk.len());
            Ok(())
        })
        .unwrap();
        assert_eq!(trickled, lengths(&data));
    }
}
