#![no_main]

use baros::delta::{Frame, header};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let head = header(bytes);
    if let Ok(frame) = Frame::parse(bytes) {
        assert_eq!(
            head.ok(),
            Some((frame.base, frame.len)),
            "the header alone reads differently from the frame"
        );
        let mut out = Vec::new();
        if frame.apply(&vec![0; frame.base.len], &mut out).is_ok() {
            assert_eq!(out.len(), frame.len, "a delta decodes to another length");
        }
    }
});
