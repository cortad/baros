#![no_main]

use baros::hub::target::RepoId;
use baros::hub::wire::{self, MAX_PARTS, Upload, usable};
use libfuzzer_sys::fuzz_target;

const OID: &str = "4bf5122f344554c53bde2ebb8cd2b7e3d1600ad631c385a5d7cce23c7785459a";

fuzz_target!(|bytes: &[u8]| {
    let size = 25;
    if let Ok(actions) = wire::batch(bytes, &[(OID.to_owned(), size)]) {
        assert_eq!(actions.len(), 1);
        match &actions[0].upload {
            Upload::Present => {}
            Upload::Whole(link) => assert!(usable(&link.href)),
            Upload::Parts {
                chunk,
                parts,
                complete,
            } => {
                assert!(usable(complete) && parts.iter().all(|p| usable(p)));
                assert_eq!(parts.len() as u64, size.div_ceil(*chunk));
                assert!(parts.len() as u64 <= MAX_PARTS);
            }
        }
    }
    if let Ok(modes) = wire::upload_modes(bytes, &["config.json", "model.safetensors"]) {
        assert_eq!(modes.len(), 2);
    }
    let _ = wire::commit_oid(bytes);
    assert!(!wire::error_text(bytes).contains(['\n', '\u{1b}']));
    if let Ok(text) = std::str::from_utf8(bytes)
        && let Ok(id) = RepoId::parse(text)
    {
        assert_eq!(RepoId::parse(&format!("hf://{id}")).unwrap(), id);
    }
});
