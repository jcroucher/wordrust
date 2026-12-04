//! E14-02: any input either streams to the end or stops at one positioned
//! error. Never a panic, a hang or a position past the input.
#![no_main]

use cms_wp::wxr::{WxrError, WxrReader};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut r = WxrReader::new(data);
    loop {
        match r.next_entry() {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(e) => {
                if let WxrError::Xml { at, .. } | WxrError::Truncated { at, .. } | WxrError::TooLarge { at } = &e {
                    assert!(at.offset <= data.len() as u64, "{e}");
                }
                let _ = e.to_string();
                break;
            }
        }
    }
    assert!(r.bytes_read() <= data.len() as u64);
});
