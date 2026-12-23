// Kani proofs (`cargo kani -p rf-core`, run by .github/workflows/fuzz.yml on Linux; Kani does not run on Windows). Each one is a
// small pure function with every input in a stated range checked at once, not sampled: no overflow, no panic, an index that stays
// inside what it indexes. Not built in a normal `cargo build` or `cargo test` (cfg(kani)).

use crate::dcjpeg::sample_row;
use crate::desktop::grid::scaled;
use crate::format::{duration_secs_from_100ns, filetime_to_unix_ms};

// to_rgb reads `d.rgb[br * bw * 3 ..]` with br from here: br must be a row that exists.
#[kani::proof]
fn sample_row_stays_inside_the_block_rows() {
    let (j, oh, rows): (usize, usize, usize) = (kani::any(), kani::any(), kani::any());
    kani::assume(oh > 0 && oh < 1 << 20 && j < oh && rows > 0 && rows < 1 << 20);
    assert!(sample_row(j, oh, rows) < rows);
}

// The grid's cell sizes are scaled by the display's scale percent: no overflow for any pixel size a monitor can have and any
// percent up to 1000, and the result fits the u32 it is cast to.
#[kani::proof]
fn scaled_does_not_overflow() {
    let (v, pct): (u32, u32) = (kani::any(), kani::any());
    kani::assume(v < 1 << 20 && pct <= 1000);
    let r = scaled(v, pct);
    assert!(u64::from(r) == (u64::from(v) * u64::from(pct) * 2 + 100) / 200);
}

// A file's duration from the OS's 100 ns ticks: any value, however large, gives a whole second count of at least 1 (never the
// "0:00" of a short clip) and does not overflow.
#[kani::proof]
fn duration_from_ticks_never_overflows() {
    let ticks: u64 = kani::any();
    match duration_secs_from_100ns(ticks) {
        None => assert!(ticks == 0),
        Some(s) => assert!(ticks != 0 && s >= 1),
    }
}

// A FILETIME read from disk can be any 64 bits (a damaged file, a hostile one): converting it never panics, and the result is
// never before the FILETIME epoch.
#[kani::proof]
fn filetime_conversion_never_panics() {
    let ft: u64 = kani::any();
    let ms = filetime_to_unix_ms(ft);
    assert!(ms >= -11_644_473_600_000);
}
