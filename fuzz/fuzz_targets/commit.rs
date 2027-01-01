#![no_main]

use baros::object::Commit;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(decoded) = Commit::decode(bytes) {
        assert_eq!(
            decoded.encode(),
            bytes,
            "one commit decodes from two encodings"
        );
    }
});
