#![no_main]

use baros::object::List;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(decoded) = List::decode(bytes) {
        assert_eq!(
            decoded.encode(),
            bytes,
            "one list decodes from two encodings"
        );
    }
});
