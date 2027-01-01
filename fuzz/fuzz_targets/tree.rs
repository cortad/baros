#![no_main]

use baros::object::Tree;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(decoded) = Tree::decode(bytes) {
        assert_eq!(
            decoded.encode(),
            bytes,
            "one tree decodes from two encodings"
        );
    }
});
