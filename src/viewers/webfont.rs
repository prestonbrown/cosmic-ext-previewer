// SPDX-License-Identifier: GPL-3.0-only

//! WOFF / WOFF2 containers → plain sfnt bytes for the font specimen path.
//!
//! The container headers are validated here against a hard size cap before
//! any decompression runs, so a hostile file cannot make the decoder allocate
//! or inflate without bound.

/// Largest sfnt (decoded) a web font may declare or expand to.
pub const MAX_SFNT_BYTES: usize = 64 * 1024 * 1024;

const WOFF1_HEADER: usize = 44;
const WOFF1_DIR_ENTRY: usize = 20;
const WOFF2_HEADER: usize = 48;

/// True when `bytes` starts with a WOFF or WOFF2 signature.
pub fn is_webfont(bytes: &[u8]) -> bool {
    bytes.starts_with(b"wOFF") || bytes.starts_with(b"wOF2")
}

/// Decode a WOFF or WOFF2 file to an in-memory sfnt.
pub fn to_sfnt(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let sfnt = if bytes.starts_with(b"wOFF") {
        check_woff1(bytes)?;
        decode_woff1(bytes)?
    } else if bytes.starts_with(b"wOF2") {
        check_woff2(bytes)?;
        woofwoof::decompress(bytes).ok_or("invalid WOFF2 data")?
    } else {
        return Err("not a WOFF or WOFF2 file".to_string());
    };
    if sfnt.len() > MAX_SFNT_BYTES {
        return Err(too_large());
    }
    Ok(sfnt)
}

/// Rebuild the sfnt from a header-checked WOFF file: inflate each table
/// (bounded by its declared size) and lay them out in directory order.
fn decode_woff1(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let bad = || "invalid WOFF data".to_string();
    let num_tables = be16(bytes, 12).ok_or_else(bad)? as usize;
    let flavor = be32(bytes, 4).ok_or_else(bad)?;

    let mut tables: Vec<([u8; 4], u32, Vec<u8>)> = Vec::with_capacity(num_tables);
    for i in 0..num_tables {
        let rec = WOFF1_HEADER + i * WOFF1_DIR_ENTRY;
        let tag: [u8; 4] = bytes[rec..rec + 4].try_into().map_err(|_| bad())?;
        let offset = be32(bytes, rec + 4).ok_or_else(bad)? as usize;
        let comp = be32(bytes, rec + 8).ok_or_else(bad)? as usize;
        let orig = be32(bytes, rec + 12).ok_or_else(bad)? as usize;
        let checksum = be32(bytes, rec + 16).ok_or_else(bad)?;
        let stored = &bytes[offset..offset + comp];
        let data = if comp == orig {
            stored.to_vec()
        } else if comp > orig {
            return Err(bad());
        } else {
            let mut out = Vec::with_capacity(orig);
            flate2::read::ZlibDecoder::new(stored)
                .take(orig as u64 + 1)
                .read_to_end(&mut out)
                .map_err(|e| format!("invalid WOFF table {}: {e}", tag_name(tag)))?;
            if out.len() != orig {
                return Err(format!("WOFF table {} has the wrong size", tag_name(tag)));
            }
            out
        };
        tables.push((tag, checksum, data));
    }

    // Binary-search hints; fields are u16 on disk, so very large counts wrap.
    let entry_selector = num_tables.max(1).ilog2();
    let search_range = 16u32 << entry_selector;
    let range_shift = (num_tables as u32 * 16).saturating_sub(search_range);
    let mut out = Vec::new();
    out.extend_from_slice(&flavor.to_be_bytes());
    out.extend_from_slice(&(num_tables as u16).to_be_bytes());
    out.extend_from_slice(&(search_range as u16).to_be_bytes());
    out.extend_from_slice(&(entry_selector as u16).to_be_bytes());
    out.extend_from_slice(&(range_shift as u16).to_be_bytes());
    let mut data_at = 12 + num_tables * 16;
    for (tag, checksum, data) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&(data_at as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        data_at += data.len().next_multiple_of(4);
    }
    for (_, _, data) in &tables {
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    Ok(out)
}

fn tag_name(tag: [u8; 4]) -> String {
    String::from_utf8_lossy(&tag).into_owned()
}

fn too_large() -> String {
    format!(
        "web font expands past the {} MiB limit",
        MAX_SFNT_BYTES >> 20
    )
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

/// Header fields shared by WOFF and WOFF2: declared file length (offset 8)
/// and declared sfnt size (offset 16), both checked against reality.
fn check_common(bytes: &[u8], min_header: usize) -> Result<(), String> {
    if bytes.len() < min_header {
        return Err("truncated web font header".to_string());
    }
    let length = be32(bytes, 8).ok_or("truncated web font header")? as usize;
    if length > bytes.len() {
        return Err("web font header length runs past end of file".to_string());
    }
    let total = be32(bytes, 16).ok_or("truncated web font header")? as usize;
    if total > MAX_SFNT_BYTES {
        return Err(too_large());
    }
    Ok(())
}

fn check_woff1(bytes: &[u8]) -> Result<(), String> {
    check_common(bytes, WOFF1_HEADER)?;
    let num_tables = be16(bytes, 12).ok_or("truncated WOFF header")? as usize;
    if num_tables == 0 {
        return Err("WOFF has no tables".to_string());
    }
    let dir_end = WOFF1_HEADER + num_tables * WOFF1_DIR_ENTRY;
    if dir_end > bytes.len() {
        return Err("WOFF table directory runs past end of file".to_string());
    }
    let mut total_orig = 0usize;
    for i in 0..num_tables {
        let rec = WOFF1_HEADER + i * WOFF1_DIR_ENTRY;
        let offset = be32(bytes, rec + 4).ok_or("truncated WOFF table directory")? as usize;
        let comp = be32(bytes, rec + 8).ok_or("truncated WOFF table directory")? as usize;
        let orig = be32(bytes, rec + 12).ok_or("truncated WOFF table directory")? as usize;
        let end = offset
            .checked_add(comp)
            .ok_or("WOFF table runs past end of file")?;
        if end > bytes.len() {
            return Err("WOFF table runs past end of file".to_string());
        }
        total_orig = total_orig.saturating_add(orig);
        if total_orig > MAX_SFNT_BYTES {
            return Err(too_large());
        }
    }
    Ok(())
}

/// Read a WOFF2 UIntBase128 at `*at`, advancing it.
fn base128(bytes: &[u8], at: &mut usize) -> Option<u32> {
    let mut value = 0u32;
    for i in 0..5 {
        let b = *bytes.get(*at)?;
        *at += 1;
        if i == 0 && b == 0x80 {
            return None;
        }
        if value > (u32::MAX >> 7) {
            return None;
        }
        value = (value << 7) | u32::from(b & 0x7f);
        if b & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn check_woff2(bytes: &[u8]) -> Result<(), String> {
    check_common(bytes, WOFF2_HEADER)?;
    let num_tables = be16(bytes, 12).ok_or("truncated WOFF2 header")? as usize;
    // Sum of the decompressed table-data block the Brotli stream must yield.
    let mut at = WOFF2_HEADER;
    let mut inflated = 0usize;
    for _ in 0..num_tables {
        let flags = *bytes.get(at).ok_or("truncated WOFF2 table directory")?;
        at += 1;
        let tag_index = flags & 0x3f;
        let transform_version = flags >> 6;
        if tag_index == 0x3f {
            at += 4;
        }
        let orig = base128(bytes, &mut at).ok_or("bad WOFF2 table directory")?;
        // glyf (10) and loca (11) are transformed at version 0; every other
        // table is transformed at any non-zero version.
        let transformed = if tag_index == 10 || tag_index == 11 {
            transform_version == 0
        } else {
            transform_version != 0
        };
        let stored = if transformed {
            base128(bytes, &mut at).ok_or("bad WOFF2 table directory")?
        } else {
            orig
        };
        inflated = inflated.saturating_add(stored as usize);
        if inflated > MAX_SFNT_BYTES {
            return Err(too_large());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ab_glyph::{Font, FontRef, GlyphId};

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("assets/{name}"))
            .unwrap_or_else(|e| panic!("fixture assets/{name} missing: {e}"))
    }

    /// Advance and outline bounds of every glyph must survive the container
    /// round trip; the expected values come from the source TTF.
    fn assert_same_glyphs(decoded: &[u8]) {
        let src_bytes = fixture("test-font-subset.ttf");
        let src = FontRef::try_from_slice(&src_bytes).unwrap();
        let got = FontRef::try_from_slice(decoded).unwrap();
        assert_eq!(got.glyph_count(), src.glyph_count());
        assert_eq!(src.glyph_count(), 96);
        for i in 0..src.glyph_count() {
            let id = GlyphId(i as u16);
            assert_eq!(
                got.h_advance_unscaled(id),
                src.h_advance_unscaled(id),
                "advance of glyph {i}"
            );
            assert_eq!(
                got.outline(id).map(|o| o.bounds),
                src.outline(id).map(|o| o.bounds),
                "bounds of glyph {i}"
            );
        }
    }

    #[test]
    fn decodes_woff() {
        assert_same_glyphs(&to_sfnt(&fixture("test-font-subset.woff")).unwrap());
    }

    #[test]
    fn decodes_woff2() {
        assert_same_glyphs(&to_sfnt(&fixture("test-font-subset.woff2")).unwrap());
    }

    #[test]
    fn decodes_woff2_with_transformed_hmtx() {
        assert_same_glyphs(&to_sfnt(&fixture("test-font-subset.hmtx.woff2")).unwrap());
    }

    #[test]
    fn rejects_non_webfont() {
        assert!(to_sfnt(b"OTTO\0\0\0\0").is_err());
        assert!(to_sfnt(b"").is_err());
        assert!(!is_webfont(b"OTTO"));
        assert!(is_webfont(b"wOFF"));
        assert!(is_webfont(b"wOF2"));
    }

    #[test]
    fn rejects_truncated_headers() {
        for name in ["test-font-subset.woff", "test-font-subset.woff2"] {
            let full = fixture(name);
            for len in [4, 11, 43, 47] {
                assert!(to_sfnt(&full[..len]).is_err(), "{name} cut to {len}");
            }
        }
    }

    #[test]
    fn rejects_header_length_past_eof() {
        for name in ["test-font-subset.woff", "test-font-subset.woff2"] {
            let mut data = fixture(name);
            let bumped = (data.len() as u32 + 1).to_be_bytes();
            data[8..12].copy_from_slice(&bumped);
            let err = to_sfnt(&data).unwrap_err();
            assert!(err.contains("past end"), "{name}: {err}");
        }
    }

    #[test]
    fn rejects_declared_sfnt_size_over_cap() {
        for name in ["test-font-subset.woff", "test-font-subset.woff2"] {
            let mut data = fixture(name);
            data[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
            let err = to_sfnt(&data).unwrap_err();
            assert!(err.contains("limit"), "{name}: {err}");
        }
    }

    #[test]
    fn rejects_woff_table_past_eof() {
        let mut data = fixture("test-font-subset.woff");
        // First directory entry: offset field at byte 48.
        let past = (data.len() as u32).to_be_bytes();
        data[48..52].copy_from_slice(&past);
        assert!(to_sfnt(&data).is_err());
    }

    #[test]
    fn rejects_woff_table_count_past_eof() {
        let mut data = fixture("test-font-subset.woff");
        data[12..14].copy_from_slice(&u16::MAX.to_be_bytes());
        assert!(to_sfnt(&data).is_err());
    }

    #[test]
    fn rejects_woff_declared_table_size_over_cap() {
        let mut data = fixture("test-font-subset.woff");
        // First directory entry: origLength field at byte 56.
        data[56..60].copy_from_slice(&u32::MAX.to_be_bytes());
        let err = to_sfnt(&data).unwrap_err();
        assert!(err.contains("limit"), "{err}");
    }

    #[test]
    fn rejects_woff2_declared_table_size_over_cap() {
        let mut data = fixture("test-font-subset.woff2");
        // First directory entry is a known-tag (flags byte) followed by its
        // UIntBase128 origLength: rewrite it to 0xFFFFFFFF.
        let flags = data[48];
        assert_ne!(flags & 0x3f, 0x3f, "fixture's first tag is not a known tag");
        let mut patched = data[..49].to_vec();
        patched.extend_from_slice(&[0x8f, 0xff, 0xff, 0xff, 0x7f]);
        let mut at = 49;
        while data[at] & 0x80 != 0 {
            at += 1;
        }
        patched.extend_from_slice(&data[at + 1..]);
        data = patched;
        let err = to_sfnt(&data).unwrap_err();
        assert!(err.contains("limit"), "{err}");
    }

    #[test]
    fn rejects_woff2_brotli_bomb() {
        // Honest-looking header and directory, but the Brotli stream expands
        // to 200 MiB of zeros.
        let started = std::time::Instant::now();
        let err = to_sfnt(&fixture("hostile-brotli-bomb.woff2")).unwrap_err();
        assert!(!err.is_empty());
        assert!(started.elapsed().as_secs() < 10, "bomb took too long");
    }

    #[test]
    fn rejects_woff_zlib_bomb() {
        use flate2::{Compression, write::ZlibEncoder};
        use std::io::Write;
        // One table whose directory claims 16 bytes but whose zlib stream
        // inflates to cap + 1 MiB.
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        let chunk = vec![0u8; 1 << 20];
        for _ in 0..(MAX_SFNT_BYTES >> 20) + 1 {
            z.write_all(&chunk).unwrap();
        }
        let stream = z.finish().unwrap();
        let mut data = vec![0u8; WOFF1_HEADER + WOFF1_DIR_ENTRY];
        data[0..4].copy_from_slice(b"wOFF");
        data[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        data[12..14].copy_from_slice(&1u16.to_be_bytes());
        data[16..20].copy_from_slice(&64u32.to_be_bytes());
        let rec = WOFF1_HEADER;
        data[rec..rec + 4].copy_from_slice(b"head");
        data[rec + 4..rec + 8]
            .copy_from_slice(&((WOFF1_HEADER + WOFF1_DIR_ENTRY) as u32).to_be_bytes());
        data[rec + 8..rec + 12].copy_from_slice(&(stream.len() as u32).to_be_bytes());
        data[rec + 12..rec + 16].copy_from_slice(&16u32.to_be_bytes());
        data.extend_from_slice(&stream);
        let total = (data.len() as u32).to_be_bytes();
        data[8..12].copy_from_slice(&total);
        let started = std::time::Instant::now();
        assert!(to_sfnt(&data).is_err());
        assert!(started.elapsed().as_secs() < 10, "bomb took too long");
    }

    #[test]
    fn corrupted_fixtures_never_panic() {
        for name in [
            "test-font-subset.woff",
            "test-font-subset.woff2",
            "test-font-subset.hmtx.woff2",
        ] {
            let good = fixture(name);
            // Every header/directory byte forced to a few hostile values.
            for i in 0..good.len().min(300) {
                for v in [0x00, 0x7f, 0x80, 0xff] {
                    let mut data = good.clone();
                    data[i] = v;
                    let _ = to_sfnt(&data);
                }
            }
            // Every truncation point, coarsely.
            for len in (0..good.len()).step_by(37) {
                let _ = to_sfnt(&good[..len]);
            }
        }
    }
}
