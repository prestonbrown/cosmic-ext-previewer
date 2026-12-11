// SPDX-License-Identifier: GPL-3.0-only

//! JPEG XL, decoded in pure Rust by jxl-oxide. The file is read under a byte
//! cap, its declared size is checked before any pixel buffer exists, and
//! the decode runs under a wall-clock limit.

use image::{DynamicImage, ImageDecoder};
use std::path::Path;
use std::time::Duration;

/// Largest file read.
pub const MAX_FILE_BYTES: u64 = 200 * 1024 * 1024;
/// Pixels a file may declare.
pub const MAX_PIXELS: u64 = 150_000_000;
pub const DECODE_LIMIT: Duration = Duration::from_secs(30);

pub const MIME_TYPES: &[&str] = &["image/jxl"];

/// Whether `path` is JPEG XL, by MIME type or extension.
pub fn is_jxl(mime: &str, path: &Path) -> bool {
    MIME_TYPES.contains(&mime)
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jxl"))
}

pub fn load(path: &Path) -> Result<DynamicImage, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_FILE_BYTES {
        return Err(format!(
            "JPEG XL file too large ({} MB limit)",
            MAX_FILE_BYTES >> 20
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    crate::thumbnail::run_with_limit(DECODE_LIMIT, move |_| decode(&bytes))
}

pub fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    let decoder = jxl_oxide::integration::JxlDecoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("JPEG XL: {e}"))?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err("JPEG XL image is too large".into());
    }
    DynamicImage::from_decoder(decoder).map_err(|e| format!("JPEG XL: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        std::fs::read("assets/test.jxl")
            .unwrap_or_else(|e| panic!("assets/test.jxl missing ({e}); see assets/README.md"))
    }

    #[test]
    fn decodes_the_fixture() {
        let img = decode(&fixture()).unwrap();
        assert_eq!((img.width(), img.height()), (96, 64));
        // The test pattern is not flat.
        let rgb = img.to_rgb8();
        let first = *rgb.get_pixel(0, 0);
        assert!(rgb.pixels().any(|p| *p != first));
    }

    #[test]
    fn a_cut_file_is_an_error_or_a_partial_picture() {
        let f = fixture();
        assert!(decode(&f[..8]).is_err(), "a header fragment has no picture");
        // jxl-oxide renders what arrived of a cut file; it must still be the
        // declared size.
        if let Ok(img) = decode(&f[..f.len() / 2]) {
            assert_eq!((img.width(), img.height()), (96, 64));
        }
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(decode(b"not a jxl").is_err());
        assert!(decode(&[0xff, 0x0a]).is_err());
        assert!(decode(&[]).is_err());
    }

    #[test]
    fn a_declared_giant_size_is_refused_before_allocating() {
        // A bare codestream: signature then a size header for 2^30 x 2^30 ("large" form).
        // SizeHeader: small=0, ysize u32-coded, ratio=0, xsize likewise.
        let mut bits: Vec<bool> = Vec::new();
        let mut put = |v: u64, n: usize| {
            for i in 0..n {
                bits.push((v >> i) & 1 == 1);
            }
        };
        put(0, 1); // small
        put(3, 2); // ysize selector: 3 => 32 bit
        put((1 << 30) - 1, 30); // ysize-1 (selector 3 is 30 bits + 1 per spec)
        put(0, 3); // ratio
        put(3, 2);
        put((1 << 30) - 1, 30);
        let mut data = vec![0xff, 0x0a];
        for chunk in bits.chunks(8) {
            let mut b = 0u8;
            for (i, bit) in chunk.iter().enumerate() {
                if *bit {
                    b |= 1 << i;
                }
            }
            data.push(b);
        }
        data.extend_from_slice(&[0; 64]);
        let start = std::time::Instant::now();
        assert!(decode(&data).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn oversized_files_are_refused_unread() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.jxl");
        std::fs::File::create(&p)
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        assert!(load(&p).unwrap_err().contains("too large"));
    }

    #[test]
    fn claims_jxl_by_mime_and_extension() {
        assert!(is_jxl("image/jxl", Path::new("/x/a")));
        assert!(is_jxl("application/octet-stream", Path::new("/x/a.JXL")));
        assert!(!is_jxl("image/png", Path::new("/x/a.png")));
    }
}
