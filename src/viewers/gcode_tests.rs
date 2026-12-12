// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use std::io::Cursor;

fn solid(w: u32, h: u32, px: [u8; 4]) -> DynamicImage {
    DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba(px)))
}

fn encode(img: &DynamicImage, fmt: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    // JPEG has no alpha channel.
    let img = if fmt == ImageFormat::Jpeg {
        DynamicImage::ImageRgb8(img.to_rgb8())
    } else {
        img.clone()
    };
    img.write_to(&mut out, fmt).unwrap();
    out.into_inner()
}

/// A QOI file made only of literal RGBA pixels.
fn qoi(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
    let mut out = b"qoif".to_vec();
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&[4, 0]);
    for _ in 0..w * h {
        out.push(0xff);
        out.extend_from_slice(&px);
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    out
}

/// A slicer comment block: `; <tag> begin WxH LEN`, base64 in 78-column
/// comment lines, `; <tag> end`.
fn block(tag: &str, w: u32, h: u32, bytes: &[u8]) -> String {
    let b64 = STANDARD.encode(bytes);
    let mut s = format!("; {tag} begin {w}x{h} {}\n", b64.len());
    for chunk in b64.as_bytes().chunks(78) {
        s.push_str("; ");
        s.push_str(std::str::from_utf8(chunk).unwrap());
        s.push('\n');
    }
    s.push_str(&format!("; {tag} end\n"));
    s
}

fn scan(head: &str, tail: &str) -> Scan {
    scan_text(head.as_bytes(), tail.as_bytes(), &CancelToken::default())
}

fn dims(s: &Scan) -> Option<(u32, u32)> {
    s.picture.as_ref().map(|p| (p.width(), p.height()))
}

#[test]
fn a_png_thumbnail_is_extracted() {
    let png = encode(&solid(48, 32, [200, 10, 10, 255]), ImageFormat::Png);
    let s = scan(&format!("; header\n{}G28\n", block("thumbnail", 48, 32, &png)), "");
    assert_eq!(dims(&s), Some((48, 32)));
    assert_eq!(s.picture.unwrap().to_rgba8().get_pixel(3, 3).0, [200, 10, 10, 255]);
}

#[test]
fn the_largest_picture_wins_whatever_the_order() {
    let small = encode(&solid(16, 16, [1, 2, 3, 255]), ImageFormat::Png);
    let big = encode(&solid(64, 64, [9, 9, 9, 255]), ImageFormat::Png);
    let mid = encode(&solid(32, 32, [5, 5, 5, 255]), ImageFormat::Png);
    let head = format!(
        "{}{}{}",
        block("thumbnail", 16, 16, &small),
        block("thumbnail", 64, 64, &big),
        block("thumbnail", 32, 32, &mid)
    );
    assert_eq!(dims(&scan(&head, "")), Some((64, 64)));
}

#[test]
fn qoi_and_jpg_variants_decode() {
    let head = block("thumbnail_QOI", 8, 6, &qoi(8, 6, [10, 200, 30, 255]));
    assert_eq!(dims(&scan(&head, "")), Some((8, 6)));
    let jpg = encode(&solid(24, 20, [30, 60, 90, 255]), ImageFormat::Jpeg);
    let head = block("thumbnail_JPG", 24, 20, &jpg);
    assert_eq!(dims(&scan(&head, "")), Some((24, 20)));
}

#[test]
fn creality_style_blocks_with_a_star_and_extra_fields_decode() {
    let png = encode(&solid(48, 48, [0, 0, 255, 255]), ImageFormat::Png);
    let b64 = STANDARD.encode(&png);
    let head = format!("; png begin 48*48 {} 3 20 1 5\n; {b64}\n; png end\n", b64.len());
    assert_eq!(dims(&scan(&head, "")), Some((48, 48)));
}

#[test]
fn a_broken_large_picture_falls_back_to_a_good_small_one() {
    let small = encode(&solid(16, 16, [1, 2, 3, 255]), ImageFormat::Png);
    let head = format!(
        "{}{}",
        block("thumbnail", 300, 300, b"this is not an image at all"),
        block("thumbnail", 16, 16, &small)
    );
    assert_eq!(dims(&scan(&head, "")), Some((16, 16)));
}

#[test]
fn no_thumbnail_means_no_picture() {
    let s = scan("G28\nG1 X10 Y10\n; thumbnail is mentioned here\n", "");
    assert!(s.picture.is_none());
}

#[test]
fn hostile_thumbnail_blocks_give_no_picture_and_no_crash() {
    // Never closed, so the block runs to the end of the data.
    let unclosed = format!("; thumbnail begin 300x300 99\n; {}\n", "A".repeat(200));
    assert!(scan(&unclosed, "").picture.is_none());
    // Invalid base64.
    assert!(scan("; thumbnail begin 4x4 10\n; !!!!%%%%\n; thumbnail end\n", "").picture.is_none());
    // Absurd declared size and length.
    let huge = "; thumbnail begin 4000000x4000000 99999999999\n; AAAA\n; thumbnail end\n";
    assert!(scan(huge, "").picture.is_none());
    // A real PNG header claiming far more pixels than the limit allows.
    let mut png = encode(&solid(2, 2, [0, 0, 0, 255]), ImageFormat::Png);
    png[16..20].copy_from_slice(&60000u32.to_be_bytes());
    png[20..24].copy_from_slice(&60000u32.to_be_bytes());
    assert!(scan(&block("thumbnail", 2, 2, &png), "").picture.is_none());
}

#[test]
fn a_multi_megabyte_single_line_is_survived() {
    let long = format!("; {}\n", "x".repeat(6 << 20));
    let s = scan(&long, &long);
    assert!(s.picture.is_none());
    let line = format!("; thumbnail begin 10x10 100\n; {}\n; thumbnail end\n", "A".repeat(6 << 20));
    assert!(scan(&line, "").picture.is_none());
}

#[test]
fn thousands_of_blocks_are_bounded() {
    let png = encode(&solid(4, 4, [1, 1, 1, 255]), ImageFormat::Png);
    let one = block("thumbnail", 4, 4, &png);
    let head = one.repeat(5000);
    let start = std::time::Instant::now();
    assert_eq!(dims(&scan(&head, "")), Some((4, 4)));
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn a_cancelled_scan_stops() {
    let png = encode(&solid(4, 4, [1, 1, 1, 255]), ImageFormat::Png);
    let cancel = CancelToken::default();
    cancel.cancel();
    let s = scan_text(block("thumbnail", 4, 4, &png).as_bytes(), b"", &cancel);
    assert!(s.picture.is_none());
}

#[test]
fn prusa_and_orca_comments_give_the_info_strip() {
    let head = "; HEADER_BLOCK_START\n; generated by OrcaSlicer 2.3.1 on 2025-11-19 at 08:41:10\n; total layer number: 240\n";
    let tail = "; filament used [mm] = 3680.43\n; filament used [g] = 10.98\n\
        ; total filament used [g] = 10.98\n; estimated printing time (normal mode) = 36m 25s\n\
        ; layer_height = 0.2\n; first_layer_height = 0.300\n";
    let i = scan(head, tail).info;
    assert_eq!(i.slicer.as_deref(), Some("OrcaSlicer 2.3.1"));
    assert_eq!(i.time.as_deref(), Some("36m 25s"));
    assert_eq!(i.filament.as_deref(), Some("10.98 g, 3.68 m"));
    assert_eq!(i.layer_height.as_deref(), Some("0.2 mm"));
    assert_eq!(i.line(), "OrcaSlicer 2.3.1  |  36m 25s  |  10.98 g, 3.68 m  |  0.2 mm layers");
}

#[test]
fn multi_extruder_filament_is_summed_when_no_total_is_given() {
    let i = scan("", "; filament used [g] = 0.00, 41.51, 1.5, 0.00\n").info;
    assert_eq!(i.filament.as_deref(), Some("43.01 g"));
}

#[test]
fn cura_comments_give_the_info_strip() {
    let head = ";FLAVOR:Marlin\n;TIME:7380\n;Filament used: 0.329575m\n;Layer height: 0.28\n;Generated with Cura_SteamEngine 5.3.1\n";
    let i = scan(head, "").info;
    assert_eq!(i.slicer.as_deref(), Some("Cura_SteamEngine 5.3.1"));
    assert_eq!(i.time.as_deref(), Some("2h 3m"));
    assert_eq!(i.filament.as_deref(), Some("0.33 m"));
    assert_eq!(i.layer_height.as_deref(), Some("0.28 mm"));
}

#[test]
fn bambu_studio_comments_give_the_info_strip() {
    let head = "; BambuStudio 01.09.1.50\n; model printing time: 33m 7s; total estimated time: 40m 19s\n";
    let tail = "; total filament length [mm] : 1234.5\n; total filament weight [g] : 3.71\n";
    let i = scan(head, tail).info;
    assert_eq!(i.slicer.as_deref(), Some("BambuStudio 01.09.1.50"));
    assert_eq!(i.time.as_deref(), Some("40m 19s"));
    assert_eq!(i.filament.as_deref(), Some("3.71 g, 1.23 m"));
}

#[test]
fn info_values_are_bounded_and_clean() {
    let head = format!("; generated by {}\u{7}\n; layer_height = {}\n", "S".repeat(5000), "9".repeat(5000));
    let i = scan(&head, "").info;
    assert!(i.slicer.unwrap().chars().count() <= 60);
    assert!(i.layer_height.is_none_or(|l| l.chars().count() <= 12));
}

#[test]
fn info_with_nothing_found_is_empty() {
    let i = scan("G28\nG1 X1\n", "M84\n").info;
    assert!(i.is_empty());
    assert_eq!(i.line(), "");
}

fn write(name: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join(name);
    std::fs::write(&p, bytes).unwrap();
    (d, p)
}

#[test]
fn only_the_head_and_the_tail_of_a_big_file_are_read() {
    let png = encode(&solid(40, 40, [7, 7, 7, 255]), ImageFormat::Png);
    let decoy = encode(&solid(99, 99, [1, 1, 1, 255]), ImageFormat::Png);
    let mut bytes = block("thumbnail", 40, 40, &png).into_bytes();
    bytes.extend(std::iter::repeat_n(b'G', 16 << 20));
    bytes.extend_from_slice(b"\n");
    bytes.extend_from_slice(block("thumbnail", 99, 99, &decoy).as_bytes());
    bytes.extend(std::iter::repeat_n(b'G', 16 << 20));
    bytes.extend_from_slice(b"\n; estimated printing time (normal mode) = 1h 2m 3s\n");
    let (_d, p) = write("big.gcode", &bytes);
    let s = scan_file(&p, &CancelToken::default()).unwrap();
    assert_eq!(dims(&s), Some((40, 40)));
    assert_eq!(s.info.time.as_deref(), Some("1h 2m 3s"));
}

#[test]
fn a_partial_first_line_of_the_tail_is_not_parsed() {
    // The tail window starts in the middle of this value.
    let mut bytes = vec![b'G'; 8 << 20];
    bytes.extend_from_slice(b"\n; layer_height = 0.");
    bytes.extend(std::iter::repeat_n(b'1', 600_000));
    bytes.extend_from_slice(b"\n; estimated printing time (normal mode) = 5m 1s\n");
    let (_d, p) = write("t.gcode", &bytes);
    let s = scan_file(&p, &CancelToken::default()).unwrap();
    assert!(s.info.layer_height.is_none());
    assert_eq!(s.info.time.as_deref(), Some("5m 1s"));
}

#[test]
fn empty_and_missing_files() {
    let (_d, p) = write("e.gcode", b"");
    let s = scan_file(&p, &CancelToken::default()).unwrap();
    assert!(s.picture.is_none() && s.info.is_empty());
    assert!(scan_file(std::path::Path::new("/nonexistent/a.gcode"), &CancelToken::default()).is_err());
}

#[test]
fn load_gives_the_picture_or_the_head_as_text() {
    let png = encode(&solid(20, 10, [3, 3, 3, 255]), ImageFormat::Png);
    let (_d, p) = write("a.gcode", format!("; generated by PrusaSlicer 2.7.0 on x\n{}", block("thumbnail", 20, 10, &png)).as_bytes());
    match load(&p).unwrap() {
        Loaded::Picture(state) => {
            assert_eq!((state.dims.width, state.dims.height), (20, 10));
            assert!(state.info.starts_with("PrusaSlicer 2.7.0"), "{}", state.info);
        }
        Loaded::Text(_) => panic!("expected the picture"),
    }
    let (_d2, q) = write("b.gcode", b"G28\nG1 X1 Y1\n");
    match load(&q).unwrap() {
        Loaded::Text(t) => {
            assert_eq!(t.content, "G28\nG1 X1 Y1\n");
            assert!(!t.truncated);
        }
        Loaded::Picture(_) => panic!("expected text"),
    }
}

#[test]
fn the_text_fallback_of_a_large_file_reads_only_a_head() {
    let mut bytes = Vec::new();
    while bytes.len() < 3 << 20 {
        bytes.extend_from_slice(b"G1 X10.000 Y20.000 E0.5 F1800\n");
    }
    let (_d, p) = write("big.gcode", &bytes);
    match load(&p).unwrap() {
        Loaded::Text(t) => {
            assert!(t.truncated);
            assert!(t.content.len() <= crate::viewers::text::MAX_READ_BYTES);
        }
        Loaded::Picture(_) => panic!("no picture expected"),
    }
}

#[test]
fn binary_junk_is_an_error_not_text() {
    let (_d, p) = write("j.gcode", &[0xff, 0xfe, 0x00, 0x80, 0x81]);
    assert!(load(&p).is_err());
}

#[test]
fn the_viewer_claims_gcode_by_extension_and_mime() {
    use crate::registry::{Rank, Viewer};
    let v = GcodeViewer;
    let plain: mime::Mime = "text/plain".parse().unwrap();
    for name in ["a.gcode", "a.GCODE", "a.gco", "a.bgcode"] {
        assert_eq!(v.supports(&plain, std::path::Path::new(name)), Rank::Preferred, "{name}");
    }
    for essence in ["text/x.gcode", "text/x-gcode", "application/x-bgcode"] {
        let m: mime::Mime = essence.parse().unwrap();
        assert_eq!(v.supports(&m, std::path::Path::new("x")), Rank::Preferred, "{essence}");
    }
    assert_eq!(v.supports(&plain, std::path::Path::new("a.txt")), Rank::None);
    assert_eq!(v.supports(&plain, std::path::Path::new("grammar.g")), Rank::None);
    assert_eq!(v.supports(&plain, std::path::Path::new("a.gcode.3mf")), Rank::None);
}

// ---- binary G-code ----

fn bgcode_block(kind: u16, compression: u16, params: &[u8], data: &[u8], uncompressed: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&compression.to_le_bytes());
    out.extend_from_slice(&(uncompressed as u32).to_le_bytes());
    if compression != 0 {
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(params);
    out.extend_from_slice(data);
    out.extend_from_slice(&[0, 0, 0, 0]); // CRC32
    out
}

fn bgcode(png: &[u8]) -> Vec<u8> {
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    let mut out = b"GCDE".to_vec();
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // CRC32 checksums
    let file_meta = b"Producer=PrusaSlicer 2.7.1\n";
    out.extend(bgcode_block(0, 0, &[0, 0], file_meta, file_meta.len()));
    let mut thumb_params = Vec::new();
    for v in [0u16, 30, 20] {
        thumb_params.extend_from_slice(&v.to_le_bytes());
    }
    out.extend(bgcode_block(5, 0, &thumb_params, png, png.len()));
    let print_meta = b"filament used [mm]=2000.5\nfilament used [g]=6.25\nestimated printing time (normal mode)=1h 2m 3s\n";
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(print_meta).unwrap();
    out.extend(bgcode_block(4, 1, &[0, 0], &z.finish().unwrap(), print_meta.len()));
    let slicer_meta = b"layer_height=0.15\n";
    out.extend(bgcode_block(2, 0, &[0, 0], slicer_meta, slicer_meta.len()));
    out.extend(bgcode_block(1, 0, &[0, 0], b"G28\n", 4));
    out
}

#[test]
fn a_binary_gcode_gives_its_thumbnail_and_metadata() {
    let png = encode(&solid(30, 20, [50, 100, 150, 255]), ImageFormat::Png);
    let (_d, p) = write("m.bgcode", &bgcode(&png));
    let s = scan_file(&p, &CancelToken::default()).unwrap();
    assert_eq!(dims(&s), Some((30, 20)));
    assert_eq!(s.info.slicer.as_deref(), Some("PrusaSlicer 2.7.1"));
    assert_eq!(s.info.time.as_deref(), Some("1h 2m 3s"));
    assert_eq!(s.info.filament.as_deref(), Some("6.25 g, 2 m"));
    assert_eq!(s.info.layer_height.as_deref(), Some("0.15 mm"));
}

#[test]
fn hostile_binary_gcode_never_panics() {
    let png = encode(&solid(30, 20, [50, 100, 150, 255]), ImageFormat::Png);
    let good = bgcode(&png);
    // Every truncation point.
    for cut in (0..good.len()).step_by(7) {
        let (_d, p) = write("t.bgcode", &good[..cut]);
        let _ = scan_file(&p, &CancelToken::default());
    }
    // A block claiming 4 GB.
    let mut lie = b"GCDE".to_vec();
    lie.extend_from_slice(&1u32.to_le_bytes());
    lie.extend_from_slice(&1u16.to_le_bytes());
    lie.extend(bgcode_block(5, 0, &[0; 6], b"x", 0xffff_fff0));
    let (_d, p) = write("l.bgcode", &lie);
    assert!(scan_file(&p, &CancelToken::default()).unwrap().picture.is_none());
    // Endless run of empty blocks.
    let mut many = b"GCDE".to_vec();
    many.extend_from_slice(&1u32.to_le_bytes());
    many.extend_from_slice(&0u16.to_le_bytes());
    for _ in 0..100_000 {
        many.extend(bgcode_block(3, 0, &[0, 0], b"", 0));
    }
    let (_d, p) = write("m.bgcode", &many);
    assert!(scan_file(&p, &CancelToken::default()).unwrap().picture.is_none());
}
