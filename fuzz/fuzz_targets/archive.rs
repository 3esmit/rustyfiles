// Feeds bytes to the archive reader as a file of each supported kind: listing and a limited extraction.
// The first byte picks the file name's extension (the format is chosen by name), the rest is the file.
#![no_main]

use libfuzzer_sys::fuzz_target;
use std::path::PathBuf;

const EXTS: &[&str] = &[
    "zip", "7z", "rar", "iso", "tar", "tar.gz", "tar.zst", "tar.xz", "tar.bz2", "gz", "xz", "zst", "bz2",
];

fn work_dir() -> PathBuf {
    // one folder per fuzzing process, emptied after every input so a long run cannot fill the disk
    let dir = std::env::temp_dir().join(format!("rf-fuzz-archive-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fuzz_target!(|data: &[u8]| {
    let Some((&pick, body)) = data.split_first() else { return };
    let ext = EXTS[pick as usize % EXTS.len()];
    let dir = work_dir();
    let file = dir.join(format!("input.{ext}"));
    let out = dir.join("out");
    let _ = std::fs::remove_dir_all(&out);
    if std::fs::write(&file, body).is_ok() {
        let _ = rf_archive::list(&file);
        let opts = rf_archive::Options { max_bytes: Some(8 << 20), ..Default::default() };
        let _ = rf_archive::extract_with(&file, &out, &opts, &mut |_| {}, &|| false);
    }
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_file(&file);
});
