//! Embeds the locale files (they stay in crates/rf-app/locales, where the translation scripts and contributors keep them).

fn main() {
    locales();
}

/// `locales/<code>.json` (UI translations, `{"<id>": "text"}`) embedded as
/// `LOCALES: &[(code, json)]`, sorted by code. Files starting with "_" are not locales.
fn locales() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../rf-app/locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut found: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let code = p.file_stem()?.to_str()?.to_string();
            (!code.starts_with('_')).then_some((code, p))
        })
        .collect();
    found.sort();
    // A `static`, not a `const`: a const is written out again where it is used, and the release build came to hold every translation
    // twice (6.8 MB more in rustyfiles.exe and in directlook.exe, seen in 0.9.8 against 0.9.4, and a start some 14 ms longer: issue 289).
    // Each file is stored DEFLATED and opened when its language is first used: 13 MB of JSON took that much of the program, which is
    // read from the disk at every start (~2 ms a MB measured on 2026-12-20), and the download carried it for every language.
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let mut out = String::from("pub static LOCALES: &[(&str, &[u8])] = &[\n");
    for (code, path) in &found {
        use std::io::Write as _;
        let json = std::fs::read(path).expect("read a locale file");
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(&json).expect("deflate a locale file");
        let packed = out_dir.join(format!("{code}.json.deflate"));
        std::fs::write(&packed, enc.finish().expect("deflate a locale file")).expect("write a locale file");
        out += &format!("    ({code:?}, include_bytes!({:?})),\n", packed.display().to_string());
    }
    out += "];\n";
    let dest = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("locales.rs");
    std::fs::write(dest, out).expect("write locales.rs");
}
