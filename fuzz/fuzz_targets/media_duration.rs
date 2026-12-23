// The duration reader parses MP4/MOV and MKV/WebM headers of any video in a folder.
#![no_main]

use libfuzzer_sys::fuzz_target;
use std::io::Cursor;

fuzz_target!(|data: &[u8]| {
    let mut r = Cursor::new(data);
    let _ = rf_core::media_duration::duration_100ns_reader(&mut r, data.len() as u64);
    // a length that lies about the file: the parsers must not trust it
    let mut r = Cursor::new(data);
    let _ = rf_core::media_duration::duration_100ns_reader(&mut r, u64::MAX / 2);
});
