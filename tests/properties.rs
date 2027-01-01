//! Properties of the chunker, the object formats and the masking that hold for any input,
//! checked on generated cases.

use proptest::collection::{btree_map, vec};
use proptest::prelude::*;

use baros::chunk::{self, MAX_SIZE, MIN_SIZE};
use baros::id::Id;
use baros::object::{Commit, Entry, FileRef, Kind, List, Signature, Tree, check_name};
use baros::redact::redact;

fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.extend_from_slice(&state.to_le_bytes());
    }
    out.truncate(len);
    out
}

fn chunks_of(data: &[u8]) -> Vec<Vec<u8>> {
    let mut chunks = Vec::new();
    chunk::split(data, |c| {
        chunks.push(c.to_vec());
        Ok(())
    })
    .unwrap();
    chunks
}

/// Where each chunk of `data` ends.
fn boundaries(data: &[u8]) -> Vec<usize> {
    chunks_of(data)
        .iter()
        .scan(0, |end, c| {
            *end += c.len();
            Some(*end)
        })
        .collect()
}

fn file_ref() -> impl Strategy<Value = FileRef> {
    let kind = prop_oneof![Just(Kind::Blob), Just(Kind::List), Just(Kind::Tree)];
    (kind, any::<[u8; 32]>(), any::<u64>()).prop_map(|(kind, seed, size)| FileRef {
        kind,
        id: Id::of(&seed),
        size,
    })
}

fn name() -> impl Strategy<Value = String> {
    "\\PC{1,16}".prop_filter("a name a working tree can hold", |n| check_name(n).is_ok())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn chunks_put_back_together_make_the_file(seed: u64, len in 0usize..8 << 20) {
        let data = noise(len, seed);
        let chunks = chunks_of(&data);
        prop_assert_eq!(chunks.concat(), data);
        if let Some((last, rest)) = chunks.split_last() {
            for c in rest {
                prop_assert!((MIN_SIZE..=MAX_SIZE).contains(&c.len()), "a chunk of {}", c.len());
            }
            // An empty file is one empty chunk.
            prop_assert!((!last.is_empty() || len == 0) && last.len() <= MAX_SIZE);
        }
    }

    #[test]
    fn an_insertion_moves_no_boundary_before_it_and_every_one_after_it_together(
        seed: u64,
        at in 0usize..(8 << 20) - 1,
        inserted in 1usize..64 << 10,
    ) {
        let data = noise(8 << 20, seed);
        let mut edited = data[..at].to_vec();
        edited.extend(noise(inserted, !seed));
        edited.extend_from_slice(&data[at..]);
        let (old, new) = (boundaries(&data), boundaries(&edited));
        let before: Vec<usize> = old.iter().copied().take_while(|&b| b <= at).collect();
        prop_assert!(new.starts_with(&before));
        if let Some(first) = old.iter().position(|&b| b >= at && new.contains(&(b + inserted))) {
            let after: Vec<usize> = old[first..].iter().map(|b| b + inserted).collect();
            prop_assert!(new.ends_with(&after));
        }
    }

    #[test]
    fn trees_decode_to_what_was_encoded(
        entries in btree_map(name(), (any::<bool>(), file_ref()), 0..40),
    ) {
        let tree = Tree {
            entries: entries
                .into_iter()
                .map(|(name, (exec, content))| Entry { name, exec, content })
                .collect(),
        };
        prop_assert_eq!(Tree::decode(&tree.encode()).unwrap(), tree);
    }

    #[test]
    fn lists_decode_to_what_was_encoded(
        chunks in vec((any::<[u8; 32]>(), 1..=MAX_SIZE as u64), 0..64),
    ) {
        let list = List {
            chunks: chunks.into_iter().map(|(seed, len)| (Id::of(&seed), len)).collect(),
        };
        prop_assert_eq!(List::decode(&list.encode()).unwrap(), list);
    }

    #[test]
    fn commits_decode_to_what_was_encoded(
        tree: [u8; 32],
        parents in vec(any::<[u8; 32]>(), 0..3),
        name in "[^<>\\p{Cc}]{1,24}",
        email in "[^<>\\p{Cc}]{0,24}",
        time: i64,
        message in "[^\\p{Cc}]{0,40}(\n[^\\p{Cc}]{0,40}){0,3}",
    ) {
        let commit = Commit {
            tree: Id::of(&tree),
            parents: parents.iter().map(|p| Id::of(p)).collect(),
            author: Signature { name, email, time },
            message,
        };
        prop_assert_eq!(Commit::decode(&commit.encode()).unwrap(), commit);
    }

    #[test]
    fn a_value_named_as_a_credential_never_reaches_the_record(
        words in vec("[a-z0-9_./=][a-z0-9_./=-]{0,11}", 0..8),
        at in 0usize..8,
        flag in prop_oneof![Just("--hf-token"), Just("--api-key"), Just("--password")],
        secret in "[A-Za-z0-9]{16,24}",
    ) {
        let mut command = words;
        let at = at.min(command.len());
        command.splice(at..at, [flag.to_owned(), secret.clone()]);
        let record = redact(&command, vec![("api_key".to_owned(), secret.clone())]);
        prop_assert_eq!(record.command.len(), command.len());
        prop_assert!(!record.command.iter().any(|a| a.contains(&secret)), "{:?}", record.command);
        prop_assert!(!record.params.iter().any(|(_, v)| v.contains(&secret)));
    }
}
