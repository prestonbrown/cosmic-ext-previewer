// SPDX-License-Identifier: GPL-3.0-only

use super::{specimen, webfont};
use crate::registry::{Rank, Viewer};
use ab_glyph::FontRef;
use mime::Mime;
use std::path::Path;

pub struct FontViewer;

impl Viewer for FontViewer {
    fn id(&self) -> &'static str {
        "font"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        match mime.essence_str() {
            "font/ttf"
            | "font/otf"
            | "font/collection"
            | "font/sfnt"
            | "application/font-sfnt"
            | "application/x-font-ttf"
            | "font/woff"
            | "font/woff2"
            | "application/font-woff"
            | "application/font-woff2"
            | "application/x-font-woff" => Rank::Preferred,
            _ => {
                if path.extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case("ttf")
                        || e.eq_ignore_ascii_case("otf")
                        || e.eq_ignore_ascii_case("ttc")
                        || e.eq_ignore_ascii_case("sfnt")
                        || e.eq_ignore_ascii_case("woff")
                        || e.eq_ignore_ascii_case("woff2")
                }) {
                    Rank::Preferred
                } else {
                    Rank::None
                }
            }
        }
    }
}

pub struct FontData {
    pub family: String,
    pub specimen: Vec<(f32, String)>,
    /// One bitmap per specimen row, drawn with the file's own glyphs.
    pub rows: Vec<Row>,
}

/// A rasterized specimen row in both ink colours (the theme picks one).
pub struct Row {
    pub light_ink: cosmic::widget::image::Handle,
    pub dark_ink: cosmic::widget::image::Handle,
    /// Size in logical pixels; the bitmap itself is `RENDER_SCALE` times larger.
    pub logical_width: f32,
    pub logical_height: f32,
}

/// Bitmaps are rasterized at this multiple of the logical size so they stay
/// sharp on HiDPI outputs and are only downsampled on 1x ones.
const RENDER_SCALE: f32 = 2.0;
/// Rows wrap at this logical width (the default preview window is narrower
/// than the longest pangram at the larger sizes).
const WRAP_LOGICAL_WIDTH: f32 = 420.0;
const LIGHT_THEME_INK: [u8; 3] = [0x20, 0x20, 0x20];
const DARK_THEME_INK: [u8; 3] = [0xee, 0xee, 0xee];

/// Load a font file and build its specimen data. WOFF/WOFF2 files are first
/// decoded to an in-memory sfnt; everything after that is format-blind. The font is validated by
/// `ab_glyph` (TrueType, OpenType/CFF, and collections all parse through
/// `FontRef`); the family name is extracted from the sfnt `name` table.
pub fn load(path: &Path) -> Result<FontData, String> {
    let mut bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if webfont::is_webfont(&bytes) {
        bytes = webfont::to_sfnt(&bytes)?;
    }
    // ab_glyph 0.2's Font trait exposes no name accessors, so the family
    // comes from a minimal name-table parse below.
    let font = FontRef::try_from_slice(&bytes).map_err(|e| e.to_string())?;
    let family = extract_family(&bytes)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            path.file_stem().map_or_else(
                || "Unknown".to_string(),
                |s| s.to_string_lossy().into_owned(),
            )
        });
    let specimen = specimen();
    let rows = specimen
        .iter()
        .map(|(size, text)| {
            let cov = specimen::rasterize(
                &font,
                text,
                size * RENDER_SCALE,
                WRAP_LOGICAL_WIDTH * RENDER_SCALE,
            )?;
            let handle = |ink| {
                cosmic::widget::image::Handle::from_rgba(cov.width, cov.height, cov.to_rgba(ink))
            };
            Ok(Row {
                light_ink: handle(LIGHT_THEME_INK),
                dark_ink: handle(DARK_THEME_INK),
                logical_width: cov.width as f32 / RENDER_SCALE,
                logical_height: cov.height as f32 / RENDER_SCALE,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(FontData {
        family,
        specimen,
        rows,
    })
}

/// Specimen lines: (font size, sample text).
fn specimen() -> Vec<(f32, String)> {
    let pangram = "The quick brown fox jumps over the lazy dog 0123456789";
    vec![
        (12.0, pangram.to_string()),
        (16.0, pangram.to_string()),
        (24.0, "ABCDEFGHIJKLMabcdefghijklm".to_string()),
        (32.0, "Ag 8 \u{2026} { [( *)".to_string()),
    ]
}

/// The bytes of table `tag` in an sfnt font (the first face of a
/// collection). Bounds-checked throughout: a malformed directory yields
/// `None` rather than panicking.
fn sfnt_table<'a>(bytes: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let u16be = |b: &[u8]| u16::from_be_bytes([b[0], b[1]]);
    let u32be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);

    if bytes.len() < 12 {
        return None;
    }
    // Font collections put the first face's table directory at the offset
    // stored in the TTC header; plain sfnt fonts start at byte 0.
    let dir = if &bytes[0..4] == b"ttcf" {
        if bytes.len() < 16 {
            return None;
        }
        u32be(&bytes[12..16]) as usize
    } else {
        0
    };
    let num_tables = u16be(bytes.get(dir + 4..dir + 6)?) as usize;
    let dir_end = dir
        .checked_add(12)?
        .checked_add(num_tables.checked_mul(16)?)?;
    if dir_end > bytes.len() {
        return None;
    }
    for i in 0..num_tables {
        let rec = dir + 12 + i * 16;
        if &bytes[rec..rec + 4] == tag {
            let start = u32be(&bytes[rec + 8..rec + 12]) as usize;
            let len = u32be(&bytes[rec + 12..rec + 16]) as usize;
            return bytes.get(start..start.checked_add(len)?);
        }
    }
    None
}

/// Extract the family name (name ID 1, falling back to the typographic
/// family ID 16) from an sfnt font's `name` table. Bounds-checked throughout:
/// any malformed table yields `None` rather than panicking.
fn extract_family(bytes: &[u8]) -> Option<String> {
    let u16be = |b: &[u8]| u16::from_be_bytes([b[0], b[1]]);
    let table = sfnt_table(bytes, b"name")?;
    if table.len() < 6 {
        return None;
    }

    // name table header: format, count, stringOffset
    let count = u16be(&table[2..4]) as usize;
    let storage = u16be(&table[4..6]) as usize;

    // Preference order: Windows/English UTF-16BE, any Windows, Mac Roman.
    let mut best: Option<(u8, String)> = None;
    for i in 0..count {
        let rec = table.get(6 + i.checked_mul(12)?..)?.get(..12)?;
        let platform = u16be(&rec[0..2]);
        let encoding = u16be(&rec[2..4]);
        let language = u16be(&rec[4..6]);
        let name_id = u16be(&rec[6..8]);
        let len = u16be(&rec[8..10]) as usize;
        let off = u16be(&rec[10..12]) as usize;
        if name_id != 1 && name_id != 16 {
            continue;
        }
        let (pref, utf16) = match (platform, encoding, language) {
            (3, _, 0x409) => (0, true),
            (3, _, _) => (1, true),
            (1, 0, _) => (2, false),
            _ => continue,
        };
        if best.as_ref().is_some_and(|(p, _)| *p <= pref) {
            continue;
        }
        let s = storage.checked_add(off)?;
        let raw = table.get(s..s.checked_add(len)?)?;
        let name = if utf16 && len.is_multiple_of(2) {
            let units: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&units).ok()?
        } else {
            String::from_utf8_lossy(raw).into_owned()
        };
        if !name.is_empty() {
            best = Some((pref, name));
        }
    }
    best.map(|(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_font_mimes() {
        let v = FontViewer;
        for essence in [
            "font/ttf",
            "font/otf",
            "font/collection",
            "font/sfnt",
            "application/font-sfnt",
            "application/x-font-ttf",
            "font/woff",
            "font/woff2",
            "application/font-woff",
        ] {
            let m: Mime = essence.parse().unwrap();
            assert_eq!(v.supports(&m, Path::new("/x/a.bin")), Rank::Preferred);
        }
    }

    #[test]
    fn supports_font_extensions() {
        let v = FontViewer;
        let oct: Mime = "application/octet-stream".parse().unwrap();
        for ext in ["ttf", "otf", "ttc", "sfnt", "woff", "woff2"] {
            let name = format!("/x/a.{ext}");
            assert_eq!(v.supports(&oct, Path::new(&name)), Rank::Preferred);
        }
        // Case-insensitive, as with the mesh viewer's .STL claim.
        assert_eq!(v.supports(&oct, Path::new("/x/A.TTC")), Rank::Preferred);
        assert_eq!(v.supports(&oct, Path::new("/x/a.SFNT")), Rank::Preferred);
        assert_eq!(v.supports(&oct, Path::new("/x/a.png")), Rank::None);
        assert_eq!(v.supports(&oct, Path::new("/x/a")), Rank::None);
    }

    #[test]
    fn routes_ttc_and_sfnt_via_mime_guess() {
        // Mirrors app.rs dispatch: mime_guess::from_path().first_or_octet_stream()
        // must still land in the font viewer for collection/sfnt suffixes.
        let v = FontViewer;
        for name in [
            "/x/a.ttc",
            "/x/a.sfnt",
            "/x/b.TTF",
            "/x/a.woff",
            "/x/b.WOFF2",
        ] {
            let mime = mime_guess::from_path(name).first_or_octet_stream();
            assert_eq!(v.supports(&mime, Path::new(name)), Rank::Preferred);
        }
    }

    #[test]
    fn loads_a_ttf_font() {
        let path = std::fs::canonicalize("assets/test-font.ttf")
            .unwrap_or_else(|e| panic!("assets/test-font.ttf missing ({e}); see assets/README.md"));
        let data = load(&path).unwrap();
        assert!(!data.family.is_empty());
        assert_eq!(data.specimen.len(), 4);
    }

    #[test]
    fn loads_woff_and_woff2_specimens() {
        for name in [
            "test-font-subset.woff",
            "test-font-subset.woff2",
            "test-font-subset.hmtx.woff2",
        ] {
            let path = std::fs::canonicalize(format!("assets/{name}")).unwrap();
            let data = load(&path).unwrap();
            assert_eq!(data.family, "Liberation Sans", "{name}");
            assert_eq!(data.specimen.len(), 4);
        }
    }

    /// Byte offset of table `tag` in the sfnt `b`.
    fn table(b: &[u8], tag: &[u8; 4]) -> usize {
        let found = sfnt_table(b, tag).unwrap_or_else(|| panic!("fixture lacks {tag:?}"));
        found.as_ptr() as usize - b.as_ptr() as usize
    }

    /// `test-font-subset.ttf` with its em size and vertical metrics replaced
    /// in `head`, `hhea` and `OS/2` (checksums are not updated; nothing here
    /// verifies them).
    fn with_metrics(upem: u16, ascender: i16, descender: i16) -> Vec<u8> {
        let mut b = std::fs::read("assets/test-font-subset.ttf")
            .expect("assets/test-font-subset.ttf missing; see assets/README.md");
        let (head, hhea, os2) = (table(&b, b"head"), table(&b, b"hhea"), table(&b, b"OS/2"));
        let (asc, desc) = (ascender.to_be_bytes(), descender.to_be_bytes());
        b[head + 18..head + 20].copy_from_slice(&upem.to_be_bytes());
        b[hhea + 4..hhea + 6].copy_from_slice(&asc);
        b[hhea + 6..hhea + 8].copy_from_slice(&desc);
        b[os2 + 68..os2 + 70].copy_from_slice(&asc);
        b[os2 + 70..os2 + 72].copy_from_slice(&desc);
        b[os2 + 74..os2 + 76].copy_from_slice(&ascender.unsigned_abs().to_be_bytes());
        b[os2 + 76..os2 + 78].copy_from_slice(&descender.unsigned_abs().to_be_bytes());
        b
    }

    /// Loads `bytes` as a font file and asserts it does not hang. The limit
    /// is loose because CI runners are slow; behaviour is checked elsewhere.
    fn load_promptly(name: &str, bytes: Vec<u8>) -> Result<FontData, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let started = std::time::Instant::now();
        let result = load(&path);
        let took = started.elapsed();
        assert!(
            took < std::time::Duration::from_secs(5),
            "{name} took {took:?}"
        );
        result
    }

    #[test]
    fn hostile_font_metrics_are_refused_promptly() {
        // Line height of tens of thousands of pixels per row.
        let tall = load_promptly("tall.ttf", with_metrics(16, i16::MAX, i16::MIN));
        assert!(tall.is_err(), "tall line height");
        // A 16-unit em with outlines and advances drawn for a 2048-unit em:
        // every word is tens of thousands of pixels wide.
        let wide = load_promptly("wide.ttf", with_metrics(16, 12, -4));
        assert!(wide.is_err(), "wide advances");
    }

    /// Sane line height and one-unit advances, so the specimen bitmap is
    /// small, but each outline is ~100x the em.
    fn giant_glyphs() -> Vec<u8> {
        let mut bytes = with_metrics(16, 12, -4);
        let (hhea, hmtx) = (table(&bytes, b"hhea"), table(&bytes, b"hmtx"));
        let metrics = u16::from_be_bytes([bytes[hhea + 34], bytes[hhea + 35]]) as usize;
        for i in 0..metrics {
            bytes[hmtx + 4 * i..hmtx + 4 * i + 2].copy_from_slice(&1u16.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn oversized_glyphs_on_a_small_line_finish_promptly() {
        let data =
            load_promptly("giant-glyphs.ttf", giant_glyphs()).expect("small bitmap still loads");
        assert_eq!(data.rows.len(), 4);
    }

    #[test]
    fn glyphs_too_large_to_rasterize_are_skipped() {
        // Drawing these outlines at this size takes over ten seconds; skipping
        // them takes milliseconds, so the limit holds on any runner.
        let bytes = giant_glyphs();
        let font = FontRef::try_from_slice(&bytes).unwrap();
        let started = std::time::Instant::now();
        specimen::rasterize(&font, "Hamburgefonstiv", 400.0, 10_000.0)
            .expect("the line itself is small");
        let took = started.elapsed();
        assert!(took < std::time::Duration::from_secs(3), "took {took:?}");
    }

    #[test]
    fn hostile_web_fonts_become_errors() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let cases: [(&str, Vec<u8>); 3] = [
            ("magic.woff2", b"wOF2".to_vec()),
            (
                "cut.woff",
                std::fs::read("assets/test-font-subset.woff")?[..60].to_vec(),
            ),
            (
                "bomb.woff2",
                std::fs::read("assets/hostile-brotli-bomb.woff2")?,
            ),
        ];
        for (name, bytes) in cases {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes)?;
            assert!(load(&p).is_err(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn rejects_garbage() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let p = dir.path().join("bad.ttf");
        std::fs::write(&p, b"not a font")?;
        assert!(load(&p).is_err());
        Ok(())
    }

    /// Hand-build a minimal sfnt font around a `name` table payload so the
    /// hostile-input tests below can pin exact parser behavior.
    fn build_font(name_table: &[u8]) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // sfnt version
        f.extend_from_slice(&1u16.to_be_bytes()); // numTables
        f.extend_from_slice(&[0u8; 6]); // searchRange et al.
        f.extend_from_slice(b"name");
        f.extend_from_slice(&0u32.to_be_bytes()); // checkSum
        f.extend_from_slice(&28u32.to_be_bytes()); // offset (12 + 16)
        f.extend_from_slice(&(name_table.len() as u32).to_be_bytes());
        f.extend_from_slice(name_table);
        f
    }

    /// name table with one Windows/English UTF-16BE record (nameID 1).
    fn name_table(encoding: u16, name_id: u16, len: u16, off: u16, storage: &[u8]) -> Vec<u8> {
        let mut t = Vec::new();
        t.extend_from_slice(&0u16.to_be_bytes()); // format
        t.extend_from_slice(&1u16.to_be_bytes()); // count
        t.extend_from_slice(&18u16.to_be_bytes()); // stringOffset (6 + 12)
        t.extend_from_slice(&3u16.to_be_bytes()); // platform: Windows
        t.extend_from_slice(&encoding.to_be_bytes());
        t.extend_from_slice(&0x0409u16.to_be_bytes()); // language: en-US
        t.extend_from_slice(&name_id.to_be_bytes());
        t.extend_from_slice(&len.to_be_bytes());
        t.extend_from_slice(&off.to_be_bytes());
        t.extend_from_slice(storage);
        t
    }

    fn utf16_be(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
    }

    #[test]
    fn extract_family_empty_input_is_none() {
        assert_eq!(extract_family(&[]), None);
    }

    #[test]
    fn extract_family_truncated_header_is_none() {
        // Valid sfnt magic but shorter than the 12-byte header.
        assert_eq!(extract_family(&0x0001_0000u32.to_be_bytes()), None);
        // Collection magic truncated before the 16-byte TTC header ends.
        let mut ttc = b"ttcf".to_vec();
        ttc.extend_from_slice(&[0u8; 8]); // 12 bytes total
        assert_eq!(extract_family(&ttc), None);
    }

    #[test]
    fn extract_family_huge_ttc_offset_is_none() {
        let mut ttc = b"ttcf".to_vec();
        ttc.extend_from_slice(&0u32.to_be_bytes()); // version
        ttc.extend_from_slice(&0u32.to_be_bytes()); // numFonts
        ttc.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes()); // bogus offset
        assert_eq!(extract_family(&ttc), None);
    }

    #[test]
    fn extract_family_huge_num_tables_is_none() {
        let mut f = 0x0001_0000u32.to_be_bytes().to_vec();
        f.extend_from_slice(&0xFFFFu16.to_be_bytes()); // numTables
        f.extend_from_slice(&[0u8; 6]);
        assert_eq!(extract_family(&f), None);
    }

    #[test]
    fn extract_family_record_past_storage_is_none() {
        let t = name_table(1, 1, 16, 0xF000, &utf16_be("TestFont"));
        assert_eq!(extract_family(&build_font(&t)), None);
    }

    #[test]
    fn extract_family_lone_surrogate_is_none() {
        let t = name_table(1, 1, 2, 0, &0xD800u16.to_be_bytes());
        assert_eq!(extract_family(&build_font(&t)), None);
    }

    #[test]
    fn extract_family_minimal_valid_name_table() {
        let t = name_table(1, 1, 16, 0, &utf16_be("TestFont"));
        assert_eq!(
            extract_family(&build_font(&t)),
            Some("TestFont".to_string())
        );
    }

    #[test]
    fn extract_family_odd_length_utf16_does_not_panic() {
        // Odd length skips the UTF-16 path and decodes lossily instead.
        let mut storage = utf16_be("TestFont");
        storage.pop(); // drop one byte -> odd length
        let t = name_table(1, 1, storage.len() as u16, 0, &storage);
        let result = extract_family(&build_font(&t));
        assert!(result.is_some());
    }
}
