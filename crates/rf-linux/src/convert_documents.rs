//! Pictures into a PDF on Linux: the Windows build's `convert_documents` (crates/rf-win/src/convert_documents.rs) with the
//! pictures read by the `image` crate, upright as their EXIF asks, instead of Windows' decoders. The PDF itself is written by
//! `rf_convert::PicturePdf`, as there, and nothing is ever replaced (`rf_convert::write_new`). The pages of a PDF into pictures
//! need a PDF renderer, which this build does not have yet.
//!
//! Runs on a worker thread: decoding blocks.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rf_convert::{PictureFormat, PictureOptions};

use crate::convert::Outcome;

/// Pictures a PDF keeps pixel for pixel: the formats that are lossless themselves. A photograph is stored as a JPEG of the
/// quality asked for, as on Windows, so a hundred photographs do not make a gigabyte.
fn kept_lossless(ext: &str) -> bool {
    !(matches!(ext, "jpg" | "jpeg" | "jpe" | "jfif" | "webp" | "heic" | "heif" | "avif" | "jxl") || rf_convert::is_camera_raw(ext))
}

/// One picture decoded, upright, as 8-bit RGBA.
fn decode_rgba(source: &Path) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let img = crate::thumbnails::open_oriented(source)?;
    let (w, h) = img.dimensions();
    Ok((w, h, img.into_raw()))
}

/// What became of a set of pictures written into one PDF.
pub struct PdfMade {
    pub path: PathBuf,
    /// Pictures that could not be read and are not in the PDF, with why.
    pub skipped: Vec<(PathBuf, String)>,
    /// Pictures in the PDF.
    pub pages: usize,
}

/// What became of one PDF turned into pictures.
pub struct PagesOutcome {
    pub source: PathBuf,
    pub result: anyhow::Result<Vec<PathBuf>>,
}

/// `sources` (in the name order of the selection) written as the pages of ONE PDF in the first picture's folder, named after
/// that folder (or the one picture). A picture that cannot be read is skipped and said in `skipped`; the PDF is made of the
/// others. `None` when cancelled before anything was written.
pub fn pictures_to_pdf(
    sources: &[PathBuf],
    options: &PictureOptions,
    cancel: &AtomicBool,
    progress: &(dyn Fn(u32, u32, &str) + Sync),
) -> anyhow::Result<Option<PdfMade>> {
    let mut ordered: Vec<&PathBuf> = sources.iter().collect();
    ordered.sort_by(|a, b| rf_convert::natural_cmp(&a.file_name().unwrap_or_default().to_string_lossy(), &b.file_name().unwrap_or_default().to_string_lossy()));
    let first = ordered.first().ok_or_else(|| anyhow::anyhow!("no pictures given"))?;
    let dir = first.parent().ok_or_else(|| anyhow::anyhow!("{} has no folder", first.display()))?;
    let total = ordered.len() as u32;
    let mut pdf = rf_convert::PicturePdf::new();
    let mut skipped = Vec::new();
    for (i, source) in ordered.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let lossless = kept_lossless(&rf_convert::ext_of(source));
        // (a decoder that panics ends this picture, not the conversion)
        let added = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (w, h, rgba) = decode_rgba(source)?;
            // a see-through photograph is flattened by the JPEG path itself; a huge lossless one would make a huge file
            let lossless = lossless && (w as u64 * h as u64) <= 24_000_000;
            pdf.add(&rgba, w, h, lossless, options.quality)
        }))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the file could not be read as a picture")));
        if let Err(e) = added {
            skipped.push(((*source).clone(), format!("{e:#}")));
        }
        progress(i as u32 + 1, total, &name);
    }
    anyhow::ensure!(!pdf.is_empty(), "none of the pictures could be read{}", skipped.first().map(|(_, why)| format!(" ({why})")).unwrap_or_default());
    let pages = pdf.len();
    // the name: the one picture's, else the folder's
    let stem = if sources.len() == 1 {
        first.file_stem().map(|s| s.to_string_lossy().into_owned())
    } else {
        dir.file_name().map(|s| s.to_string_lossy().into_owned())
    }
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| first.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "pictures".into()));
    let bytes = pdf.finish(&stem);
    let path = rf_convert::write_new(dir, &format!("{stem}.pdf"), &bytes)?;
    Ok(Some(PdfMade { path, skipped, pages }))
}

/// Each picture of `sources` as a PDF of its own next to it.
pub fn pictures_to_pdfs(sources: &[PathBuf], options: &PictureOptions, cancel: &AtomicBool, progress: &(dyn Fn(u32, u32, &str) + Sync)) -> Vec<Outcome> {
    let total = sources.len() as u32;
    let mut out = Vec::new();
    for (i, source) in sources.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let result = pictures_to_pdf(std::slice::from_ref(source), options, cancel, &|_, _, _| {})
            .and_then(|made| made.map(|m| m.path).ok_or_else(|| anyhow::anyhow!("cancelled")));
        let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        out.push(Outcome { source: source.clone(), result });
        progress(i as u32 + 1, total, &name);
    }
    out
}

/// The pages of a PDF as pictures: not on Linux yet (it needs a PDF renderer).
pub fn pdf_pages(
    sources: &[PathBuf],
    _format: PictureFormat,
    _options: &PictureOptions,
    _dpi: u32,
    _cancel: &AtomicBool,
    _progress: &(dyn Fn(u32, u32, &str) + Sync),
) -> Vec<PagesOutcome> {
    sources
        .iter()
        .map(|s| PagesOutcome { source: s.clone(), result: Err(anyhow::anyhow!("PDF conversion is not implemented on Linux yet")) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rf-topdf-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn picture(path: &Path, w: u32, h: u32) {
        image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 30])).save(path).unwrap();
    }

    #[test]
    fn pictures_become_the_pages_of_one_pdf_named_after_their_folder() {
        let d = folder("one");
        picture(&d.join("b.png"), 40, 30);
        picture(&d.join("a.jpg"), 30, 40);
        std::fs::write(d.join("broken.png"), b"not a picture").unwrap();
        let sources = vec![d.join("b.png"), d.join("broken.png"), d.join("a.jpg")];
        let made = pictures_to_pdf(&sources, &PictureOptions::default(), &AtomicBool::new(false), &|_, _, _| {}).unwrap().unwrap();
        assert_eq!(made.pages, 2);
        assert_eq!(made.skipped.len(), 1);
        assert_eq!(made.skipped[0].0, d.join("broken.png"));
        let name = d.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(made.path, d.join(format!("{name}.pdf")));
        assert!(std::fs::read(&made.path).unwrap().starts_with(b"%PDF"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn each_picture_can_be_a_pdf_of_its_own_and_nothing_is_replaced() {
        let d = folder("each");
        picture(&d.join("x.png"), 10, 10);
        std::fs::write(d.join("x.pdf"), b"already here").unwrap();
        let out = pictures_to_pdfs(&[d.join("x.png")], &PictureOptions::default(), &AtomicBool::new(false), &|_, _, _| {});
        let made = out[0].result.as_ref().unwrap();
        assert_ne!(made, &d.join("x.pdf"));
        assert_eq!(std::fs::read(d.join("x.pdf")).unwrap(), b"already here");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_cancelled_conversion_writes_nothing() {
        let d = folder("cancel");
        picture(&d.join("x.png"), 10, 10);
        let made = pictures_to_pdf(&[d.join("x.png")], &PictureOptions::default(), &AtomicBool::new(true), &|_, _, _| {}).unwrap();
        assert!(made.is_none());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
