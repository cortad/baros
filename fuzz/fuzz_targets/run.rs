#![no_main]

use baros::object::Run;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(decoded) = Run::decode(bytes) {
        assert_eq!(
            decoded.encode(),
            bytes,
            "one run decodes from two encodings"
        );
    }
});
