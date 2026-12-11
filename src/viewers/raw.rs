// SPDX-License-Identifier: GPL-3.0-only

//! Camera RAW files (CR2, CR3, NEF, NRW, ARW, SR2, SRF, ORF, RW2, RAF, DNG,
//! PEF, SRW): the largest JPEG preview the camera embedded, upright by the
//! file's EXIF orientation. The sensor data is never demosaiced.
//!
//! Every format keeps its previews differently:
//! - TIFF-based files (everything but CR3 and RAF) list them in the IFD
//!   tree, as a `JPEGInterchangeFormat` pair, a single-strip JPEG, or
//!   Panasonic's `JpgFromRaw`.
//! - CR3 is ISO-BMFF; the previews sit in `uuid` boxes.
//! - RAF has its own header naming the JPEG's offset and length.
//! - A file whose IFDs yield nothing (Olympus keeps previews in its maker
//!   note) is searched for JPEG streams instead.
//!
//! The file is hostile input: all reads are bounded by the file length and
//! a per-preview byte cap, IFD walks keep a visited set and count limits,
//! and the decoded size is checked before pixels are allocated.

use crate::registry::{Rank, Viewer};
use image::DynamicImage;
use mime::Mime;
use std::collections::HashSet;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;

pub struct RawViewer;

impl Viewer for RawViewer {
    fn id(&self) -> &'static str {
        "raw"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        if is_raw(mime.essence_str(), path) {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

/// Extensions of the RAW formats handled here.
pub const EXTENSIONS: &[&str] = &[
    "cr2", "cr3", "nef", "nrw", "arw", "sr2", "srf", "orf", "rw2", "raf", "dng", "pef", "srw",
];

/// MIME types shared-mime-info gives those files; the thumbnailer keyfile
/// lists the same set.
pub const MIME_TYPES: &[&str] = &[
    "image/x-canon-cr2",
    "image/x-canon-cr3",
    "image/x-nikon-nef",
    "image/x-nikon-nrw",
    "image/x-sony-arw",
    "image/x-sony-sr2",
    "image/x-sony-srf",
    "image/x-olympus-orf",
    "image/x-panasonic-rw2",
    "image/x-panasonic-raw",
    "image/x-fuji-raf",
    "image/x-adobe-dng",
    "image/x-pentax-pef",
    "image/x-samsung-srw",
];

/// Whether `path` is a camera RAW file, by MIME type or extension.
pub fn is_raw(mime: &str, path: &Path) -> bool {
    MIME_TYPES.contains(&mime)
        || path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Largest preview read into memory.
pub const MAX_PREVIEW_BYTES: u64 = 64 * 1024 * 1024;
/// Pixels a preview may declare before it is refused.
pub const MAX_PREVIEW_PIXELS: u64 = 150_000_000;
/// Bytes at the start of a file searched for JPEG streams as a last resort.
const SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SCAN_HITS: usize = 16;
const MAX_IFDS: usize = 64;
const MAX_IFD_ENTRIES: u16 = 2048;
const MAX_IFD_DEPTH: usize = 5;
const MAX_BOXES: usize = 4096;

/// Positioned, bounds-checked reads of the file.
struct Src {
    file: File,
    len: u64,
}

impl Src {
    fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        Ok(Self { file, len })
    }

    /// `n` bytes at `off`, clipped to the end of the file: callers that
    /// index into the result check its length.
    fn read(&self, off: u64, n: u64) -> Option<Vec<u8>> {
        if off >= self.len || n > MAX_PREVIEW_BYTES {
            return None;
        }
        let n = n.min(self.len - off) as usize;
        let mut buf = vec![0u8; n];
        self.file.read_exact_at(&mut buf, off).ok()?;
        Some(buf)
    }
}

/// A JPEG stream somewhere in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Jpeg {
    off: u64,
    len: u64,
    width: u32,
    height: u32,
}

impl Jpeg {
    fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// Dimensions from the first SOF marker of a JPEG header in `buf`.
fn jpeg_dims(buf: &[u8]) -> Option<(u32, u32)> {
    if !buf.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut i = 2;
    while i + 4 <= buf.len() {
        if buf[i] != 0xff {
            return None;
        }
        let m = buf[i + 1];
        if m == 0xff {
            i += 1;
            continue;
        }
        if m == 0xd8 || (0xd0..=0xd7).contains(&m) || m == 0x01 {
            i += 2;
            continue;
        }
        if m == 0xd9 || m == 0xda {
            return None;
        }
        let seg = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
        if matches!(m, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            let b = buf.get(i + 4..i + 9)?;
            let h = u32::from(u16::from_be_bytes([b[1], b[2]]));
            let w = u32::from(u16::from_be_bytes([b[3], b[4]]));
            return (w > 0 && h > 0).then_some((w, h));
        }
        if seg < 2 {
            return None;
        }
        i += 2 + seg;
    }
    None
}

/// Length of the JPEG stream at the start of `buf`: up to and including its
/// EOI marker. `None` when the stream is cut off.
fn jpeg_len(buf: &[u8]) -> Option<usize> {
    if !buf.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut i = 2;
    while i + 2 <= buf.len() {
        if buf[i] != 0xff {
            // Entropy-coded bytes between a SOS header and the next marker.
            i += 1;
            continue;
        }
        let m = buf[i + 1];
        match m {
            0xd9 => return Some(i + 2),
            0x00 | 0xd0..=0xd7 | 0x01 | 0xd8 => i += 2,
            0xff => i += 1,
            _ => {
                let seg = u16::from_be_bytes([*buf.get(i + 2)?, *buf.get(i + 3)?]) as usize;
                if seg < 2 {
                    return None;
                }
                i += 2 + seg;
            }
        }
    }
    None
}

/// A candidate preview at `off`, `len` bytes long (or, for 0, as long as
/// its markers say), with its dimensions read from the header.
fn probe(src: &Src, off: u64, len: u64) -> Option<Jpeg> {
    if off.checked_add(len)? > src.len && len != 0 {
        return None;
    }
    let head = src.read(off, if len == 0 { MAX_PREVIEW_BYTES } else { len })?;
    let (width, height) = jpeg_dims(&head[..head.len().min(512 * 1024)])?;
    let len = if len == 0 {
        jpeg_len(&head)? as u64
    } else {
        len
    };
    Some(Jpeg {
        off,
        len,
        width,
        height,
    })
}

#[derive(Clone, Copy)]
struct Endian {
    big: bool,
}

impl Endian {
    fn u16(self, b: &[u8]) -> u16 {
        let a = [b[0], b[1]];
        if self.big {
            u16::from_be_bytes(a)
        } else {
            u16::from_le_bytes(a)
        }
    }
    fn u32(self, b: &[u8]) -> u32 {
        let a = [b[0], b[1], b[2], b[3]];
        if self.big {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        }
    }
}

struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    /// The four value bytes: the value itself or the offset to it.
    value: [u8; 4],
}

impl Entry {
    /// A single SHORT or LONG value.
    fn scalar(&self, e: Endian) -> Option<u32> {
        if self.count != 1 {
            return None;
        }
        match self.kind {
            3 => Some(u32::from(e.u16(&self.value))),
            4 => Some(e.u32(&self.value)),
            _ => None,
        }
    }
}

/// What the IFD walk collects.
#[derive(Default)]
struct Walk {
    previews: Vec<Jpeg>,
    /// IFD0's orientation tag.
    orientation: Option<u16>,
    seen: HashSet<u64>,
    ifds: usize,
}

fn read_ifd(src: &Src, e: Endian, off: u64) -> Option<(Vec<Entry>, u64)> {
    let count = src.read(off, 2).filter(|b| b.len() == 2)?;
    let n = e.u16(&count);
    if n == 0 || n > MAX_IFD_ENTRIES {
        return None;
    }
    let body = src.read(off + 2, u64::from(n) * 12 + 4)?;
    if body.len() < usize::from(n) * 12 + 4 {
        return None;
    }
    let entries = body
        .chunks_exact(12)
        .take(usize::from(n))
        .map(|c| Entry {
            tag: e.u16(&c[0..2]),
            kind: e.u16(&c[2..4]),
            count: e.u32(&c[4..8]),
            value: [c[8], c[9], c[10], c[11]],
        })
        .collect();
    let next = e.u32(&body[usize::from(n) * 12..]);
    Some((entries, u64::from(next)))
}

fn walk_ifd(src: &Src, e: Endian, off: u64, depth: usize, is_ifd0: bool, w: &mut Walk) {
    if depth > MAX_IFD_DEPTH || w.ifds >= MAX_IFDS || !w.seen.insert(off) {
        return;
    }
    w.ifds += 1;
    let Some((entries, next)) = read_ifd(src, e, off) else {
        return;
    };
    let find = |tag: u16| entries.iter().find(|x| x.tag == tag);
    let scalar = |tag: u16| find(tag).and_then(|x| x.scalar(e));
    if is_ifd0 {
        w.orientation = scalar(0x0112).map(|v| v as u16);
    }
    // JPEGInterchangeFormat / ...Length.
    if let (Some(o), Some(l)) = (scalar(0x0201), scalar(0x0202))
        && let Some(j) = probe(src, u64::from(o), u64::from(l))
    {
        w.previews.push(j);
    }
    // A JPEG-compressed single strip (Compression 6 or 7).
    if matches!(scalar(0x0103), Some(6 | 7))
        && let (Some(o), Some(l)) = (scalar(0x0111), scalar(0x0117))
        && let Some(j) = probe(src, u64::from(o), u64::from(l))
    {
        w.previews.push(j);
    }
    // Panasonic JpgFromRaw: UNDEFINED bytes whose offset is the JPEG.
    if let Some(x) = find(0x002e)
        && x.kind == 7
        && x.count > 4
        && let Some(j) = probe(src, u64::from(e.u32(&x.value)), u64::from(x.count))
    {
        w.previews.push(j);
    }
    // SubIFDs and the Exif IFD.
    for tag in [0x014a_u16, 0x8769] {
        let Some(x) = find(tag) else { continue };
        if x.kind != 4 || x.count == 0 || x.count > 16 {
            continue;
        }
        if x.count == 1 {
            walk_ifd(src, e, u64::from(e.u32(&x.value)), depth + 1, false, w);
        } else if let Some(list) = src.read(u64::from(e.u32(&x.value)), u64::from(x.count) * 4) {
            for c in list.chunks_exact(4) {
                walk_ifd(src, e, u64::from(e.u32(c)), depth + 1, false, w);
            }
        }
    }
    if next != 0 {
        walk_ifd(src, e, next, depth, false, w);
    }
}

/// Previews and orientation from a TIFF-structured RAW.
fn tiff_previews(src: &Src) -> Option<Walk> {
    let head = src.read(0, 8).filter(|h| h.len() == 8)?;
    let e = match &head[0..2] {
        b"II" => Endian { big: false },
        b"MM" => Endian { big: true },
        _ => return None,
    };
    // 42 is TIFF; Olympus ORF and Panasonic RW2 use their own magic.
    if !matches!(e.u16(&head[2..4]), 42 | 0x4f52 | 0x5352 | 0x55) {
        return None;
    }
    let mut w = Walk::default();
    walk_ifd(src, e, u64::from(e.u32(&head[4..8])), 0, true, &mut w);
    Some(w)
}

/// The JPEG a Fujifilm RAF names in its header.
fn raf_preview(src: &Src) -> Option<Jpeg> {
    let head = src.read(0, 96).filter(|h| h.len() == 96)?;
    if !head.starts_with(b"FUJIFILMCCD-RAW ") {
        return None;
    }
    let off = u64::from(u32::from_be_bytes(head[84..88].try_into().ok()?));
    let len = u64::from(u32::from_be_bytes(head[88..92].try_into().ok()?));
    probe(src, off, len)
}

/// Previews in a Canon CR3's `uuid` boxes (ISO-BMFF).
fn cr3_previews(src: &Src) -> Vec<Jpeg> {
    let mut out = Vec::new();
    let Some(head) = src.read(0, 12).filter(|h| h.len() == 12) else {
        return out;
    };
    if &head[4..12] != b"ftypcrx " {
        return out;
    }
    let mut boxes = 0;
    cr3_boxes(src, 0, src.len, 0, &mut boxes, &mut out);
    out
}

fn cr3_boxes(
    src: &Src,
    start: u64,
    end: u64,
    depth: usize,
    count: &mut usize,
    out: &mut Vec<Jpeg>,
) {
    let mut pos = start;
    while pos + 8 <= end && *count < MAX_BOXES {
        *count += 1;
        let Some(h) = src.read(pos, 16) else { return };
        let size32 = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        let kind = [h[4], h[5], h[6], h[7]];
        let (hdr, size) = match size32 {
            0 => (8, end - pos),
            1 if h.len() >= 16 => (
                16,
                u64::from_be_bytes([h[8], h[9], h[10], h[11], h[12], h[13], h[14], h[15]]),
            ),
            n => (8, n),
        };
        if size < hdr || pos + size > end {
            return;
        }
        let body = (pos + hdr, pos + size);
        match &kind {
            b"moov" if depth == 0 => cr3_boxes(src, body.0, body.1, depth + 1, count, out),
            b"uuid" => {
                // The payload holds a 16-byte UUID, then either child boxes
                // (PRVW, THMB) or JPEG data. Take every JPEG found by
                // scanning for its start-of-image marker.
                if let Some(data) = src.read(body.0, (body.1 - body.0).min(MAX_PREVIEW_BYTES)) {
                    let mut i = 16.min(data.len());
                    while let Some(p) = data[i..].windows(3).position(|w| w == [0xff, 0xd8, 0xff]) {
                        let at = i + p;
                        if let Some(n) = jpeg_len(&data[at..])
                            && let Some((width, height)) = jpeg_dims(&data[at..at + n])
                        {
                            out.push(Jpeg {
                                off: body.0 + at as u64,
                                len: n as u64,
                                width,
                                height,
                            });
                            i = at + n;
                        } else {
                            i = at + 3;
                        }
                    }
                }
            }
            _ => {}
        }
        pos += size;
    }
}

/// Last resort: JPEG streams found by their start-of-image marker in the
/// first part of the file.
fn scanned_previews(src: &Src) -> Vec<Jpeg> {
    let mut out = Vec::new();
    let end = src.len.min(SCAN_BYTES);
    let chunk = 1u64 << 20;
    let mut pos = 0;
    let mut hits = 0;
    while pos < end && hits < MAX_SCAN_HITS {
        let Some(buf) = src.read(pos, chunk + 2) else {
            break;
        };
        let mut i = 0;
        while let Some(p) = buf[i..].windows(3).position(|w| w == [0xff, 0xd8, 0xff]) {
            let at = pos + (i + p) as u64;
            i += p + 3;
            if at >= pos + chunk {
                break;
            }
            hits += 1;
            if let Some(j) = probe(src, at, 0) {
                out.push(j);
            }
            if hits >= MAX_SCAN_HITS {
                break;
            }
        }
        pos += chunk;
    }
    out
}

/// The preview to show and the container's orientation tag.
fn best_preview(src: &Src) -> Result<(Jpeg, Option<u16>), String> {
    let mut previews = Vec::new();
    let mut orientation = None;
    if let Some(j) = raf_preview(src) {
        previews.push(j);
    } else if let Some(w) = tiff_previews(src) {
        previews = w.previews;
        orientation = w.orientation;
    } else {
        previews = cr3_previews(src);
    }
    if previews.is_empty() {
        previews = scanned_previews(src);
    }
    previews
        .into_iter()
        .filter(|j| j.pixels() <= MAX_PREVIEW_PIXELS)
        .max_by_key(|j| (j.pixels(), j.len))
        .map(|j| (j, orientation))
        .ok_or_else(|| "no embedded JPEG preview".to_string())
}

/// The embedded preview of the RAW file at `path`, upright.
pub fn load(path: &Path) -> Result<DynamicImage, String> {
    use image::ImageDecoder;
    let src = Src::open(path)?;
    let (jpeg, container_orientation) = best_preview(&src)?;
    let bytes = src
        .read(jpeg.off, jpeg.len)
        .ok_or("preview is outside the file")?;
    let mut decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&bytes))
        .map_err(|e| format!("preview: {e}"))?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PREVIEW_PIXELS {
        return Err("preview is too large".into());
    }
    // The container's tag wins: previews rarely carry their own.
    let orientation = container_orientation
        .and_then(|o| u8::try_from(o).ok())
        .and_then(image::metadata::Orientation::from_exif)
        .or_else(|| decoder.orientation().ok());
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| format!("preview: {e}"))?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A JPEG `w`x`h`: left half red, right half blue.
    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, _| {
            if x < w / 2 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            }
        });
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
            .encode_image(&img)
            .unwrap();
        out
    }

    /// `jpeg` with an Exif APP1 segment carrying `orientation`.
    fn jpeg_with_orientation(w: u32, h: u32, orientation: u16) -> Vec<u8> {
        let mut tiff = b"II*\0\x08\0\0\0\x01\0".to_vec();
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let mut seg = b"Exif\0\0".to_vec();
        seg.extend_from_slice(&tiff);
        let mut out = vec![0xff, 0xd8, 0xff, 0xe1];
        out.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&seg);
        out.extend_from_slice(&jpeg(w, h)[2..]);
        out
    }

    /// One little-endian IFD: entries are (tag, type, count, value).
    fn ifd(entries: &[(u16, u16, u32, u32)], next: u32) -> Vec<u8> {
        let mut out = (entries.len() as u16).to_le_bytes().to_vec();
        for &(tag, kind, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&next.to_le_bytes());
        out
    }

    fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn pixel(img: &DynamicImage, x: u32, y: u32) -> [u8; 3] {
        let p = img.to_rgb8().get_pixel(x, y).0;
        [p[0], p[1], p[2]]
    }

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| x.abs_diff(y) < 40)
    }

    /// A CR2-shaped file: IFD0 is a JPEG strip (the big preview, with the
    /// orientation tag), IFD1 a small thumbnail by JPEGInterchangeFormat.
    fn cr2(orientation: u16) -> Vec<u8> {
        let big = jpeg(64, 32);
        let thumb = jpeg(16, 8);
        let ifd0_len = 2 + 5 * 12 + 4;
        let ifd1_len = 2 + 2 * 12 + 4;
        let ifd1_at = 8 + ifd0_len;
        let big_at = ifd1_at + ifd1_len;
        let thumb_at = big_at + big.len();
        let mut f = b"II*\0\x08\0\0\0".to_vec();
        f.extend(ifd(
            &[
                (0x0103, 3, 1, 6),
                (0x0111, 4, 1, big_at as u32),
                (0x0112, 3, 1, u32::from(orientation)),
                (0x0117, 4, 1, big.len() as u32),
                (0x0100, 3, 1, 64),
            ],
            ifd1_at as u32,
        ));
        f.extend(ifd(
            &[
                (0x0201, 4, 1, thumb_at as u32),
                (0x0202, 4, 1, thumb.len() as u32),
            ],
            0,
        ));
        f.extend(&big);
        f.extend(&thumb);
        f
    }

    #[test]
    fn cr2_shows_the_largest_preview_upright() {
        let dir = tempfile::tempdir().unwrap();
        let img = load(&write(&dir, "a.cr2", &cr2(1))).unwrap();
        assert_eq!((img.width(), img.height()), (64, 32));
        assert!(near(pixel(&img, 5, 16), RED) && near(pixel(&img, 60, 16), BLUE));
    }

    #[test]
    fn the_container_orientation_turns_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        // 6 = rotate 90 clockwise: the left (red) half ends up on top.
        let img = load(&write(&dir, "a.cr2", &cr2(6))).unwrap();
        assert_eq!((img.width(), img.height()), (32, 64));
        assert!(near(pixel(&img, 16, 5), RED), "{:?}", pixel(&img, 16, 5));
        assert!(near(pixel(&img, 16, 60), BLUE));
    }

    #[test]
    fn nef_style_subifd_preview_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let big = jpeg(48, 32);
        let ifd0_len = 2 + 2 * 12 + 4;
        let sub_at = 8 + ifd0_len;
        let sub_len = 2 + 3 * 12 + 4;
        let big_at = sub_at + sub_len;
        let mut f = b"MM\0*".to_vec();
        // Big-endian files need big-endian IFDs; reuse the LE builder by
        // byte-swapping each field.
        f.extend_from_slice(&8u32.to_be_bytes());
        let be_ifd = |entries: &[(u16, u16, u32, u32)], next: u32| {
            let mut out = (entries.len() as u16).to_be_bytes().to_vec();
            for &(tag, kind, count, value) in entries {
                out.extend_from_slice(&tag.to_be_bytes());
                out.extend_from_slice(&kind.to_be_bytes());
                out.extend_from_slice(&count.to_be_bytes());
                if kind == 3 && count == 1 {
                    out.extend_from_slice(&(value as u16).to_be_bytes());
                    out.extend_from_slice(&[0, 0]);
                } else {
                    out.extend_from_slice(&value.to_be_bytes());
                }
            }
            out.extend_from_slice(&next.to_be_bytes());
            out
        };
        f.extend(be_ifd(
            &[(0x0112, 3, 1, 1), (0x014a, 4, 1, sub_at as u32)],
            0,
        ));
        f.extend(be_ifd(
            &[
                (0x0103, 3, 1, 7),
                (0x0111, 4, 1, big_at as u32),
                (0x0117, 4, 1, big.len() as u32),
            ],
            0,
        ));
        f.extend(&big);
        let img = load(&write(&dir, "a.nef", &f)).unwrap();
        assert_eq!((img.width(), img.height()), (48, 32));
    }

    #[test]
    fn raf_uses_its_header_offsets_and_the_jpegs_own_orientation() {
        let dir = tempfile::tempdir().unwrap();
        let j = jpeg_with_orientation(64, 32, 3);
        let mut f = b"FUJIFILMCCD-RAW 0201FF129502".to_vec();
        f.resize(84, 0);
        f.extend_from_slice(&100u32.to_be_bytes());
        f.extend_from_slice(&(j.len() as u32).to_be_bytes());
        f.resize(100, 0);
        f.extend(&j);
        f.extend_from_slice(&[0; 64]);
        let img = load(&write(&dir, "a.raf", &f)).unwrap();
        assert_eq!((img.width(), img.height()), (64, 32));
        // 3 = rotated 180: red moves to the right.
        assert!(near(pixel(&img, 60, 16), RED) && near(pixel(&img, 5, 16), BLUE));
    }

    #[test]
    fn cr3_takes_the_largest_jpeg_in_its_uuid_boxes() {
        let dir = tempfile::tempdir().unwrap();
        let bx = |kind: &[u8; 4], body: &[u8]| {
            let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            v.extend_from_slice(kind);
            v.extend_from_slice(body);
            v
        };
        let uuid = |jpegs: &[Vec<u8>]| {
            let mut body = vec![0xAB; 16];
            for j in jpegs {
                body.extend_from_slice(&[0, 0, 0, 0]);
                body.extend_from_slice(j);
            }
            bx(b"uuid", &body)
        };
        let mut f = bx(b"ftyp", b"crx \0\0\0\x01crx isom");
        f.extend(bx(b"moov", &uuid(&[jpeg(16, 8)])));
        f.extend(uuid(&[jpeg(64, 32), jpeg(32, 16)]));
        f.extend(bx(b"mdat", &[0u8; 32]));
        let img = load(&write(&dir, "a.cr3", &f)).unwrap();
        assert_eq!((img.width(), img.height()), (64, 32));
    }

    #[test]
    fn a_maker_note_preview_is_found_by_scanning() {
        let dir = tempfile::tempdir().unwrap();
        // An ORF-style header whose IFD0 lists no preview, then padding and a JPEG.
        let mut f = b"IIRO\x08\0\0\0".to_vec();
        f.extend(ifd(&[(0x0100, 3, 1, 4000)], 0));
        f.extend_from_slice(&[0x11; 300]);
        f.extend(jpeg(40, 20));
        f.extend_from_slice(&[0x22; 100]);
        let img = load(&write(&dir, "a.orf", &f)).unwrap();
        assert_eq!((img.width(), img.height()), (40, 20));
    }

    #[test]
    fn rw2_jpg_from_raw_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let j = jpeg(32, 24);
        let at = 8 + 2 + 12 + 4;
        let mut f = b"IIU\0\x08\0\0\0".to_vec();
        f.extend(ifd(&[(0x002e, 7, j.len() as u32, at as u32)], 0));
        f.extend(&j);
        let img = load(&write(&dir, "a.rw2", &f)).unwrap();
        assert_eq!((img.width(), img.height()), (32, 24));
    }

    #[test]
    fn ifd_loops_end_with_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        // IFD0 points to itself as next IFD and as its own SubIFD.
        let mut f = b"II*\0\x08\0\0\0".to_vec();
        f.extend(ifd(&[(0x014a, 4, 1, 8)], 8));
        let e = load(&write(&dir, "loop.dng", &f)).unwrap_err();
        assert!(e.contains("no embedded JPEG preview"), "{e}");
    }

    #[test]
    fn subifd_chains_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        // 200 IFDs, each the SubIFD of the one before.
        let mut f = b"II*\0\x08\0\0\0".to_vec();
        for i in 0..200u32 {
            let next_at = 8 + (i + 1) * 18;
            f.extend(ifd(&[(0x014a, 4, 1, next_at)], 0));
        }
        let start = std::time::Instant::now();
        assert!(load(&write(&dir, "chain.dng", &f)).is_err());
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn malformed_ifds_are_errors_not_panics() {
        let dir = tempfile::tempdir().unwrap();
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("huge entry count", {
                let mut f = b"II*\0\x08\0\0\0".to_vec();
                f.extend_from_slice(&65535u16.to_le_bytes());
                f
            }),
            ("ifd offset past the end", b"II*\0\xff\xff\xff\x7f".to_vec()),
            ("header only", b"II*\0".to_vec()),
            ("empty", Vec::new()),
            ("preview offset past the end", {
                let mut f = b"II*\0\x08\0\0\0".to_vec();
                f.extend(ifd(&[(0x0201, 4, 1, 0xffff_0000), (0x0202, 4, 1, 100)], 0));
                f
            }),
            ("preview length overflows", {
                let mut f = b"II*\0\x08\0\0\0".to_vec();
                f.extend(ifd(&[(0x0201, 4, 1, 20), (0x0202, 4, 1, u32::MAX)], 0));
                f
            }),
            ("subifd list past the end", {
                let mut f = b"II*\0\x08\0\0\0".to_vec();
                f.extend(ifd(&[(0x014a, 4, 16, 0xffff_ff00)], 0));
                f
            }),
            ("raf offsets outside", {
                let mut f = b"FUJIFILMCCD-RAW 0201FF129502".to_vec();
                f.resize(84, 0);
                f.extend_from_slice(&0xffff_fff0u32.to_be_bytes());
                f.extend_from_slice(&0xffff_fff0u32.to_be_bytes());
                f.resize(120, 0);
                f
            }),
            ("cr3 box lies about its size", {
                let mut f = b"\0\0\0\x14ftypcrx \0\0\0\x01crx ".to_vec();
                f.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
                f.extend_from_slice(b"uuid");
                f.extend_from_slice(&[0; 40]);
                f
            }),
        ];
        for (name, bytes) in cases {
            let p = write(&dir, "bad.raw.cr2", &bytes);
            assert!(load(&p).is_err(), "{name} should be refused");
        }
    }

    #[test]
    fn a_truncated_only_preview_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let j = jpeg(64, 32);
        let at = 8 + 2 + 2 * 12 + 4;
        let mut f = b"II*\0\x08\0\0\0".to_vec();
        f.extend(ifd(
            &[(0x0201, 4, 1, at as u32), (0x0202, 4, 1, j.len() as u32)],
            0,
        ));
        f.extend(&j);
        assert!(load(&write(&dir, "whole.cr2", &f)).is_ok());
        f.truncate(f.len() - 10);
        let e = load(&write(&dir, "cut.cr2", &f)).unwrap_err();
        assert!(e.contains("no embedded JPEG preview"), "{e}");
    }

    #[test]
    fn a_preview_declaring_a_giant_size_is_refused_before_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = jpeg(16, 16);
        // SOF0 height and width live 5 and 7 bytes past the marker.
        let sof = j.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        j[sof + 5..sof + 7].copy_from_slice(&60000u16.to_be_bytes());
        j[sof + 7..sof + 9].copy_from_slice(&60000u16.to_be_bytes());
        let at = 8 + 2 + 2 * 12 + 4;
        let mut f = b"II*\0\x08\0\0\0".to_vec();
        f.extend(ifd(
            &[(0x0201, 4, 1, at as u32), (0x0202, 4, 1, j.len() as u32)],
            0,
        ));
        f.extend(&j);
        let e = load(&write(&dir, "big.cr2", &f)).unwrap_err();
        assert!(
            e.contains("no embedded JPEG preview") || e.contains("too large"),
            "{e}"
        );
    }

    #[test]
    fn jpeg_len_stops_at_the_eoi_and_not_at_a_thumbnail_inside_exif() {
        let mut f = jpeg_with_orientation(16, 8, 1);
        let n = f.len();
        f.extend_from_slice(&[0xaa; 50]);
        assert_eq!(jpeg_len(&f), Some(n));
        assert_eq!(jpeg_len(&f[..n - 10]), None);
        assert_eq!(jpeg_dims(&f), Some((16, 8)));
    }

    #[test]
    fn claims_raw_by_extension_and_mime() {
        assert!(is_raw(
            "application/octet-stream",
            Path::new("/x/IMG_1.CR2")
        ));
        assert!(is_raw("application/octet-stream", Path::new("/x/a.dng")));
        assert!(is_raw("image/x-fuji-raf", Path::new("/x/noext")));
        assert!(!is_raw("image/jpeg", Path::new("/x/a.jpg")));
        assert!(!is_raw("image/tiff", Path::new("/x/a.tif")));
    }
}
