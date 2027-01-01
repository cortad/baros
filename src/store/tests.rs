use super::*;
use crate::chunk;
use crate::object::FileRef;

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("objects"));
    (dir, store)
}

/// Little-endian fp32 weights that drift a little from one version to the next, as they do
/// between checkpoints of one training run.
fn checkpoint(values: usize, version: u32) -> Vec<u8> {
    (0..values)
        .flat_map(|i| {
            let x = i as f32;
            let w = (x * 0.618).sin() * 0.05 + version as f32 * (x * 1.7).cos() * 2e-4;
            w.to_le_bytes()
        })
        .collect()
}

fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

/// Stores `bytes` as the new version of a file whose previous version is `was`.
fn put(store: &Store, bytes: &[u8], was: Option<FileRef>) -> FileRef {
    let mut previous = was.map(|was| store.previous(was).unwrap());
    chunk::digest_at(bytes, |id, chunk, at| match (at, &mut previous) {
        (Some(at), Some(previous)) => store.insert_against(id, chunk, at, previous),
        _ => store.insert(id, chunk),
    })
    .unwrap()
}

fn chunks(store: &Store, file: &FileRef) -> Vec<Id> {
    store
        .placed(&file.id, &mut 0)
        .unwrap()
        .into_iter()
        .map(|(id, ..)| id)
        .collect()
}

fn whole(store: &Store, file: &FileRef) -> Vec<u8> {
    chunks(store, file)
        .iter()
        .flat_map(|id| store.read(id).unwrap())
        .collect()
}

fn decodes(store: &Store, id: &Id) -> u32 {
    let mut budget = MAX_DECODES;
    store.read_within(id, &mut Vec::new(), &mut budget).unwrap();
    MAX_DECODES - budget
}

#[test]
fn writes_are_idempotent_and_verified_on_read() {
    let (_dir, store) = store();
    let id = store.write(b"checkpoint").unwrap();
    assert_eq!(store.write(b"checkpoint").unwrap(), id);
    assert_eq!(store.read(&id).unwrap(), b"checkpoint");

    fs::write(store.path(&id), b"tampered!!").unwrap();
    assert!(store.read(&id).unwrap_err().to_string().contains("corrupt"));

    fs::write(store.path(&id), b"torn").unwrap();
    store.insert(&id, b"checkpoint").unwrap();
    assert_eq!(store.read(&id).unwrap(), b"checkpoint");
    store.persist().unwrap();
}

#[test]
fn a_new_checkpoint_is_stored_as_deltas_and_reads_back_byte_for_byte() {
    let (_dir, store) = store();
    let (old, new) = (checkpoint(1 << 20, 0), checkpoint(1 << 20, 1));
    let was = put(&store, &old, None);
    let now = put(&store, &new, Some(was));
    assert_eq!(now.kind, Kind::List);
    let ids = chunks(&store, &now);
    assert!(ids.iter().all(|id| !store.path(id).exists()));
    assert!(
        ids.iter()
            .all(|id| store.has_delta(id) && store.contains(id))
    );
    let frames: u64 = ids
        .iter()
        .map(|id| fs::metadata(store.delta_path(id)).unwrap().len())
        .sum();
    assert!(
        frames < new.len() as u64 * 7 / 8,
        "{frames} bytes of deltas"
    );
    assert_eq!(whole(&store, &now), new);
    assert_eq!(whole(&store, &was), old);
    store.persist().unwrap();
}

#[test]
fn chunks_that_do_not_shrink_are_stored_whole() {
    let (_dir, store) = store();
    let was = put(&store, &noise(3 << 20, 1), None);
    let new = noise(3 << 20, 2);
    let now = put(&store, &new, Some(was));
    for id in chunks(&store, &now) {
        assert!(store.path(&id).exists() && !store.delta_path(&id).exists());
    }
    assert_eq!(whole(&store, &now), new);
}

#[test]
fn a_longer_version_stores_the_bytes_past_the_old_end_whole() {
    let (_dir, store) = store();
    let was = put(&store, &checkpoint(1 << 20, 0), None);
    let mut new = checkpoint(1 << 20, 1);
    new.extend(noise(2 << 20, 3));
    let now = put(&store, &new, Some(was));
    let pieces = store.placed(&now.id, &mut 0).unwrap();
    let (past, _, _) = pieces.last().unwrap();
    assert!(store.path(past).exists());
    assert!(store.has_delta(&pieces[0].0));
    assert_eq!(whole(&store, &now), new);
}

#[test]
fn every_version_of_a_long_series_reads_within_the_decode_bound() {
    let (_dir, store) = store();
    let mut versions = Vec::new();
    let mut was = None;
    for version in 0..12 {
        let bytes = checkpoint(1 << 20, version);
        let file = put(&store, &bytes, was);
        versions.push((file, bytes));
        was = Some(file);
    }
    let mut cut = false;
    for (n, (file, bytes)) in versions.iter().enumerate() {
        for id in chunks(&store, file) {
            assert!(decodes(&store, &id) <= MAX_DECODES);
            cut |= n > 0 && store.path(&id).exists();
        }
        assert_eq!(&whole(&store, file), bytes);
    }
    assert!(cut, "no chain was cut by storing a chunk whole");
}

#[test]
fn a_chain_longer_than_the_bound_is_refused_on_read() {
    let (_dir, store) = store();
    let mut was = b"version 00".to_vec();
    store.write(&was).unwrap();
    let mut ids = Vec::new();
    for version in 1..=MAX_DECODES + 1 {
        let bytes = format!("version {version:02}").into_bytes();
        let base = Base {
            kind: Kind::Blob,
            id: Id::of(&was),
            offset: 0,
            len: bytes.len(),
        };
        let frame = delta::encode(&bytes, &base, &was).unwrap();
        ids.push(Id::of(&bytes));
        write_atomic_in(&store.delta_path(&Id::of(&bytes)), &frame, false).unwrap();
        was = bytes;
    }
    let (last, within) = ids.split_last().unwrap();
    assert_eq!(decodes(&store, within.last().unwrap()), MAX_DECODES);
    let refused = store.read(last).unwrap_err();
    assert!(
        format!("{refused:#}").contains(&format!("more than {MAX_DECODES} deltas")),
        "{refused:#}"
    );
}

#[test]
fn a_delta_that_names_itself_as_its_base_is_refused() {
    let (_dir, store) = store();
    let list = List {
        chunks: vec![(Id::of(b"chunk"), 5)],
    };
    for (kind, bytes) in [
        (Kind::Blob, checkpoint(1000, 1)),
        (Kind::List, list.encode()),
    ] {
        let id = Id::of(&bytes);
        let base = Base {
            kind,
            id,
            offset: 0,
            len: bytes.len(),
        };
        let frame = delta::encode(&bytes, &base, &vec![0; bytes.len()]).unwrap();
        write_atomic_in(&store.delta_path(&id), &frame, false).unwrap();
        assert!(store.contains(&id));
        let refused = store.read(&id).unwrap_err();
        assert!(
            format!("{refused:#}").contains("deltas to read"),
            "{refused:#}"
        );
    }
}

#[test]
fn a_malformed_or_wrong_delta_is_corrupt() {
    let (_dir, store) = store();
    let was = put(&store, &checkpoint(1 << 20, 0), None);
    let now = put(&store, &checkpoint(1 << 20, 1), Some(was));
    let id = chunks(&store, &now)[0];
    let path = store.delta_path(&id);
    let good = fs::read(&path).unwrap();

    let mut flipped = good.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    let mut other_base = good.clone();
    other_base[9..41].copy_from_slice(was.id.as_bytes());
    other_base[8] = b'b';
    for bad in [flipped, good[..good.len() / 2].to_vec(), other_base] {
        fs::write(&path, &bad).unwrap();
        let refused = store.read(&id).unwrap_err();
        assert!(format!("{refused:#}").contains("corrupt"), "{refused:#}");
    }
}

/// `frame` with its first two planes swapped, lengths included, so it still parses and
/// decompresses.
fn with_planes_swapped(frame: &[u8]) -> Vec<u8> {
    let sizes = delta::HEADER_LEN - 16;
    let size = |p: usize| u32::from_le_bytes(frame[sizes + 4 * p..][..4].try_into().unwrap());
    let (first, second) = (size(0), size(1));
    let mut out = frame[..delta::HEADER_LEN].to_vec();
    out[sizes..sizes + 4].copy_from_slice(&second.to_le_bytes());
    out[sizes + 4..sizes + 8].copy_from_slice(&first.to_le_bytes());
    let (a, rest) = frame[delta::HEADER_LEN..].split_at(first as usize);
    let (b, rest) = rest.split_at(second as usize);
    out.extend([b, a, rest].concat());
    out
}

#[test]
fn a_frame_that_does_not_decode_to_its_chunk_is_stored_whole() {
    let (_dir, store) = store();
    let (old, new) = (checkpoint(1 << 16, 0), checkpoint(1 << 16, 1));
    let id = Id::of(&new);
    let base = Base {
        kind: Kind::Blob,
        id: Id::of(&old),
        offset: 0,
        len: old.len(),
    };
    let good = delta::encode(&new, &base, &old).unwrap();
    let bad = with_planes_swapped(&good);
    let mut decoded = Vec::new();
    Frame::parse(&bad)
        .unwrap()
        .apply(&old, &mut decoded)
        .unwrap();
    assert_ne!(decoded, new);

    store.insert_frame(&id, &new, &bad, &old).unwrap();
    assert!(store.path(&id).exists() && !store.delta_path(&id).exists());
    assert_eq!(store.read(&id).unwrap(), new);

    fs::remove_file(store.path(&id)).unwrap();
    store.insert_frame(&id, &new, &good, &old).unwrap();
    assert!(!store.path(&id).exists() && store.has_delta(&id));
}

#[test]
fn a_delta_in_place_is_never_replaced() {
    let (_dir, store) = store();
    let was = put(&store, &checkpoint(1 << 20, 0), None);
    let now = put(&store, &checkpoint(1 << 20, 1), Some(was));
    let id = chunks(&store, &now)[0];
    let path = store.delta_path(&id);
    let first = fs::read(&path).unwrap();
    crate::fs::create_atomic_in(&path, b"another writer's frame").unwrap();
    assert_eq!(fs::read(&path).unwrap(), first);
    let left: Vec<_> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with(crate::fs::TEMP_PREFIX)
        })
        .collect();
    assert!(left.is_empty(), "the temporary file is removed");
}

#[test]
fn both_forms_live_side_by_side_and_the_whole_one_wins() {
    let (_dir, store) = store();
    let was = put(&store, &checkpoint(1 << 20, 0), None);
    let new = checkpoint(1 << 20, 1);
    let now = put(&store, &new, Some(was));
    let pieces = store.placed(&now.id, &mut 0).unwrap();
    let (id, at, len) = pieces[0];
    let bytes = &new[at as usize..(at + len) as usize];

    store.insert(&id, bytes).unwrap();
    assert!(
        !store.path(&id).exists(),
        "a delta is not stored again whole"
    );
    fs::write(store.path(&id), b"").unwrap();
    assert_eq!(
        store.read(&id).unwrap(),
        bytes,
        "an empty whole file is a torn write"
    );
    fs::write(store.path(&id), bytes).unwrap();
    fs::write(store.delta_path(&id), b"garbage").unwrap();
    assert_eq!(store.read(&id).unwrap(), bytes);

    fs::remove_file(store.path(&id)).unwrap();
    assert!(
        !store.contains(&id),
        "a delta file shorter than its header is a torn write"
    );
    let mut previous = store.previous(was).unwrap();
    store.insert_against(&id, bytes, at, &mut previous).unwrap();
    assert!(
        store.path(&id).exists(),
        "a torn delta is left in place and the chunk stored whole"
    );
    assert_eq!(store.read(&id).unwrap(), bytes);
    store.persist().unwrap();
}
