//! A file of a version read from the store as a stream, so a checkpoint of many gigabytes is
//! hashed and uploaded without being held in memory.

use std::io::{self, Read};

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};

use crate::id::Id;
use crate::object::{FileRef, Kind};
use crate::repo::Repo;

/// How many bytes of a file the Hub looks at to tell text from binary.
const SAMPLE: usize = 512;

pub struct Content<'a> {
    repo: &'a Repo,
    chunks: std::vec::IntoIter<(Id, u64)>,
    buf: Vec<u8>,
    at: usize,
}

impl<'a> Content<'a> {
    /// Opens `file`, refusing a chunk list whose lengths do not add up to the file's size.
    pub fn open(repo: &'a Repo, file: &FileRef) -> Result<Content<'a>> {
        let chunks = match file.kind {
            Kind::Blob => vec![(file.id, file.size)],
            Kind::List => repo.list(&file.id)?.chunks,
            Kind::Tree => bail!("a tree is not a file"),
        };
        let total = chunks
            .iter()
            .try_fold(0u64, |sum, (_, len)| sum.checked_add(*len));
        if total != Some(file.size) {
            bail!(
                "{} does not hold the {} bytes of its file",
                file.id.short(),
                file.size
            );
        }
        Ok(Content {
            repo,
            chunks: chunks.into_iter(),
            buf: Vec::new(),
            at: 0,
        })
    }
}

impl Read for Content<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.at == self.buf.len() {
            let Some((id, len)) = self.chunks.next() else {
                return Ok(0);
            };
            self.repo
                .store
                .read_into(&id, &mut self.buf)
                .map_err(io::Error::other)?;
            if self.buf.len() as u64 != len {
                let error = format!("chunk {} is not the size its list gives", id.short());
                return Err(io::Error::other(error));
            }
            self.at = 0;
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// A file's SHA-256 in hex, which names it as an LFS object, and its first bytes.
pub fn digest(repo: &Repo, file: &FileRef) -> Result<(String, Vec<u8>)> {
    let mut content = Content::open(repo, file)?;
    let mut hasher = Sha256::new();
    let mut sample = Vec::with_capacity(SAMPLE);
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = content.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let room = SAMPLE - sample.len();
        sample.extend_from_slice(&buf[..n.min(room)]);
        hasher.update(&buf[..n]);
    }
    let hex = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((hex, sample))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk;

    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect()
    }

    #[test]
    fn reads_a_chunked_file_back_whole() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let bytes = noise(9 << 20);
        let file = chunk::digest(&bytes[..], |id, c| repo.store.insert(id, c)).unwrap();
        assert_eq!(file.kind, Kind::List);
        let mut read = Vec::new();
        Content::open(&repo, &file)
            .unwrap()
            .read_to_end(&mut read)
            .unwrap();
        assert!(read == bytes);
        let (hex, sample) = digest(&repo, &file).unwrap();
        let expected: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(hex, expected);
        assert_eq!(sample, bytes[..SAMPLE]);
    }

    #[test]
    fn refuses_a_file_whose_size_disagrees_with_its_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let bytes = noise(6 << 20);
        let mut file = chunk::digest(&bytes[..], |id, c| repo.store.insert(id, c)).unwrap();
        file.size -= 1;
        assert!(Content::open(&repo, &file).is_err());
        let mut blob = FileRef {
            kind: Kind::Blob,
            id: repo.store.write(b"weights").unwrap(),
            size: 7,
        };
        assert_eq!(digest(&repo, &blob).unwrap().1, b"weights");
        blob.size = 8;
        assert!(digest(&repo, &blob).is_err());
    }
}
