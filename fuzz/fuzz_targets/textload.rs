// The text viewer guesses the encoding of any file and decodes it.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = rf_core::textload::detect_and_decode(data);
    let _ = rf_core::wintags::ini_text(data);
});
