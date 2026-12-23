// The thumbnail decoder reads camera and web JPEGs from anywhere; a release build aborts on a panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // a file that starts like a JPEG gets much further than random bytes
    let mut bytes = vec![0xFF, 0xD8];
    bytes.extend_from_slice(data);
    for skip_rows in [false, true] {
        let _ = rf_core::dcjpeg::decode(&bytes, 64, 1, skip_rows, &|| {});
    }
});
