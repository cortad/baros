#![no_main]

use baros::delta::Frame;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(frame) = Frame::parse(bytes) {
        let mut out = Vec::new();
        if frame.apply(&vec![0; frame.base.len], &mut out).is_ok() {
            assert_eq!(out.len(), frame.len, "a delta decodes to another length");
        }
    }
});
