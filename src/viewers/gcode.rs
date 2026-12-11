// SPDX-License-Identifier: GPL-3.0-only

//! G-code (`.gcode`, `.gco`, `.g`, `.bgcode`): the picture the slicer embedded
//! in the file, with a one-line summary read from its comments. Only the head
//! and the tail of the file are read, so a multi-hundred-megabyte file
//! previews as fast as a small one.
//!
//! Pictures sit in comment blocks, base64 encoded (PrusaSlicer, OrcaSlicer,
//! Bambu Studio, Cura and Creality Print differ only in the tag):
//!
//! ```text
//! ; thumbnail begin 300x300 15880
//! ; iVBORw0KGgo...
//! ; thumbnail end
//! ```
//!
//! Binary G-code (Prusa's `.bgcode`) keeps them in thumbnail blocks.

use crate::registry::{Rank, Viewer};
use crate::viewers::image::Dimensions;
use crate::viewers::load::CancelToken;
use crate::viewers::text;
use base64::Engine;
use base64::alphabet::STANDARD as B64_ALPHABET;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use image::DynamicImage;
use mime::Mime;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Bytes read from the start of the file: header comments and the pictures.
const HEAD_BYTES: u64 = 4 << 20;
/// Bytes read from the end: the slicer's statistics and settings.
const TAIL_BYTES: u64 = 512 << 10;
/// Base64 characters accepted for one picture.
const MAX_PICTURE_B64: usize = 3 << 20;
/// Picture blocks considered, in file order.
const MAX_CANDIDATES: usize = 16;
/// Largest picture side, declared or decoded.
const MAX_SIDE: u32 = 4096;
/// Decoder allocation limit for one picture.
const MAX_DECODE_BYTES: u64 = 128 << 20;
/// Longest part of a line looked at when it is not picture data.
const LINE_LOOKAT: usize = 512;
/// How often (in lines) scanning looks at the cancel flag.
const CANCEL_STRIDE: usize = 4096;
/// Longest value shown in the summary.
const MAX_SLICER_CHARS: usize = 60;
const MAX_VALUE_CHARS: usize = 20;
const MAX_LAYER_CHARS: usize = 8;

/// Binary G-code limits: blocks read before the G-code itself begins, and the
/// largest block body read.
const BGCODE_MAX_BLOCKS: usize = 64;
const BGCODE_MAX_BLOCK_BYTES: u64 = 8 << 20;

const EXTENSIONS: &[&str] = &["gcode", "gco", "g", "bgcode"];
pub const MIMES: &[&str] = &["text/x.gcode", "text/x-gcode", "application/x-gcode", "application/x-bgcode"];

pub fn is_gcode_path(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
}

pub struct GcodeViewer;

impl Viewer for GcodeViewer {
    fn id(&self) -> &'static str {
        "gcode"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        if MIMES.contains(&mime.essence_str()) || is_gcode_path(path) {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

/// What the slicer says about the print, each part when present.
#[derive(Default, Debug, Clone)]
pub struct Info {
    pub slicer: Option<String>,
    pub time: Option<String>,
    pub filament: Option<String>,
    pub layer_height: Option<String>,
}

impl Info {
    pub fn is_empty(&self) -> bool {
        self.slicer.is_none()
            && self.time.is_none()
            && self.filament.is_none()
            && self.layer_height.is_none()
    }

    /// The summary shown under the picture; empty when nothing was found.
    pub fn line(&self) -> String {
        let layers = self.layer_height.as_ref().map(|l| format!("{l} layers"));
        [&self.slicer, &self.time, &self.filament, &layers]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join("  |  ")
    }
}

/// What reading a file's ends found.
pub struct Scan {
    pub picture: Option<DynamicImage>,
    pub info: Info,
}

/// Raw facts gathered from comments before they are formatted.
#[derive(Default)]
struct Facts {
    slicer: Option<String>,
    time: Option<String>,
    grams_total: Option<f64>,
    grams: Option<f64>,
    millimetres: Option<f64>,
    layer_height: Option<String>,
}

impl Facts {
    fn into_info(self) -> Info {
        let grams = self.grams_total.or(self.grams);
        let filament = match (grams, self.millimetres) {
            (None, None) => None,
            (g, mm) => Some(
                [g.map(|g| format!("{} g", number(g))), mm.map(|mm| format!("{} m", number(mm / 1000.0)))]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        };
        Info {
            slicer: self.slicer,
            time: self.time,
            filament,
            layer_height: self.layer_height.map(|l| format!("{l} mm")),
        }
    }

    /// Records one `key = value` fact; the first one found for a key wins.
    fn set(&mut self, key: &str, value: &str) {
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "estimated printing time (normal mode)" | "total estimated time" => {
                set_once(&mut self.time, clean(value, MAX_VALUE_CHARS));
            }
            // Cura: whole seconds.
            "time" => {
                if let Ok(secs) = value.parse::<u64>() {
                    set_once(&mut self.time, Some(duration(secs)));
                }
            }
            "total filament used [g]" | "total filament weight [g]" => {
                set_once(&mut self.grams_total, sum(value));
            }
            "filament used [g]" => set_once(&mut self.grams, sum(value)),
            "filament used [mm]" | "total filament length [mm]" => {
                set_once(&mut self.millimetres, sum(value));
            }
            // Cura: metres with a unit.
            "filament used" => {
                if let Some(m) = value.strip_suffix('m').and_then(sum) {
                    set_once(&mut self.millimetres, Some(m * 1000.0));
                }
            }
            "layer_height" | "layer height" => {
                if value.parse::<f64>().is_ok() {
                    set_once(&mut self.layer_height, clean(value, MAX_LAYER_CHARS));
                }
            }
            "producer" => set_once(&mut self.slicer, clean(value, MAX_SLICER_CHARS)),
            _ => {}
        }
    }

    /// One comment line, without its leading `;`.
    fn comment(&mut self, text: &str) {
        let text = text.trim();
        let lower = text.to_ascii_lowercase();
        for marker in ["generated by ", "generated with "] {
            if let Some(at) = lower.find(marker) {
                let rest = &text[at + marker.len()..];
                let rest = rest.find(" on ").map_or(rest, |i| &rest[..i]);
                set_once(&mut self.slicer, clean(rest, MAX_SLICER_CHARS));
                return;
            }
        }
        if lower.starts_with("bambustudio") {
            set_once(&mut self.slicer, clean(text, MAX_SLICER_CHARS));
            return;
        }
        // Bambu Studio puts two facts on one line: `a: x; b: y`.
        for part in text.split(';') {
            if let Some(at) = part.find(['=', ':']) {
                self.set(&part[..at], &part[at + 1..]);
            }
        }
    }
}

fn set_once<T>(slot: &mut Option<T>, value: Option<T>) {
    if slot.is_none() {
        *slot = value;
    }
}

/// Printable text of at most `max` characters; `None` when empty.
fn clean(s: &str, max: usize) -> Option<String> {
    let s: String = s.chars().filter(|c| !c.is_control()).take(max).collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// The sum of a comma-separated list of numbers; `None` if any is not one.
fn sum(s: &str) -> Option<f64> {
    s.split(',').try_fold(0.0, |acc, n| {
        n.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| acc + v)
    })
}

/// Up to two decimals, trailing zeros dropped.
fn number(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn duration(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m {s}s"),
        _ => format!("{h}h {m}m"),
    }
}

/// One picture block found in the comments.
struct Candidate {
    area: u64,
    base64: Vec<u8>,
}

/// The tag, side lengths and block length of a `<tag> begin WxH LEN` comment.
fn picture_begin(text: &str) -> Option<(String, u32, u32)> {
    let mut t = text.split_whitespace();
    let tag = t.next()?.to_ascii_lowercase();
    if !(tag.starts_with("thumbnail") || matches!(tag.as_str(), "png" | "jpg" | "jpeg" | "qoi")) {
        return None;
    }
    if t.next()? != "begin" {
        return None;
    }
    let (w, h) = t.next()?.split_once(['x', '*'])?;
    Some((tag, w.parse().ok()?, h.parse().ok()?))
}

fn is_picture_end(text: &str, tag: &str) -> bool {
    let mut t = text.split_whitespace();
    t.next().is_some_and(|x| x.eq_ignore_ascii_case(tag)) && t.next() == Some("end")
}

/// Everything the comments in `data` say: picture blocks into `candidates`,
/// facts into `facts`.
fn read_comments(data: &[u8], candidates: &mut Vec<Candidate>, facts: &mut Facts, cancel: &CancelToken) {
    let mut open: Option<(String, Candidate, bool)> = None;
    for (n, line) in data.split(|&b| b == b'\n').enumerate() {
        if n % CANCEL_STRIDE == 0 && cancel.is_cancelled() {
            return;
        }
        if let Some((tag, cand, overflow)) = &mut open {
            let body = line.strip_prefix(b";").unwrap_or(line);
            let body = &body[..body.len().min(LINE_LOOKAT)];
            let as_text = String::from_utf8_lossy(body);
            if is_picture_end(&as_text, tag) {
                let (_, cand, overflow) = open.take().unwrap();
                if !overflow {
                    candidates.push(cand);
                }
                continue;
            }
            let body = line.strip_prefix(b";").unwrap_or(line);
            if cand.base64.len() + body.len() > MAX_PICTURE_B64 {
                *overflow = true;
                cand.base64 = Vec::new();
            } else if !*overflow {
                cand.base64.extend(body.iter().filter(|b| !b.is_ascii_whitespace()));
            }
            continue;
        }
        let Some(body) = line.strip_prefix(b";") else {
            continue;
        };
        let text = String::from_utf8_lossy(&body[..body.len().min(LINE_LOOKAT)]);
        if let Some((tag, w, h)) = picture_begin(text.trim_start()) {
            if candidates.len() < MAX_CANDIDATES && (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h) {
                let cand = Candidate { area: u64::from(w) * u64::from(h), base64: Vec::new() };
                open = Some((tag, cand, false));
            }
            continue;
        }
        facts.comment(&text);
    }
}

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &B64_ALPHABET,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// The image in `bytes` (PNG, JPEG or QOI, sniffed from the content), within
/// the size limits.
fn decode_picture(bytes: &[u8]) -> Option<DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    reader.decode().ok()
}

/// The largest candidate that decodes.
fn best_picture(mut candidates: Vec<Candidate>, cancel: &CancelToken) -> Option<DynamicImage> {
    candidates.sort_by_key(|c| std::cmp::Reverse(c.area));
    candidates.iter().find_map(|c| {
        if cancel.is_cancelled() {
            return None;
        }
        decode_picture(&BASE64.decode(&c.base64).ok()?)
    })
}

/// Reads text G-code from the `head` and `tail` of a file.
pub fn scan_text(head: &[u8], tail: &[u8], cancel: &CancelToken) -> Scan {
    let mut candidates = Vec::new();
    let mut facts = Facts::default();
    read_comments(head, &mut candidates, &mut facts, cancel);
    read_comments(tail, &mut candidates, &mut facts, cancel);
    Scan { picture: best_picture(candidates, cancel), info: facts.into_info() }
}

fn read_range(file: &mut std::fs::File, from: u64, len: u64) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(from))?;
    let mut buf = Vec::new();
    file.take(len).read_to_end(&mut buf)?;
    Ok(buf)
}

/// Reads the head and tail of the G-code at `path`, text or binary.
pub fn scan_file(path: &Path, cancel: &CancelToken) -> Result<Scan, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let head = read_range(&mut file, 0, HEAD_BYTES.min(len)).map_err(|e| e.to_string())?;
    if head.starts_with(b"GCDE") {
        return Ok(scan_bgcode(&mut file, len, cancel));
    }
    let tail_from = len.saturating_sub(TAIL_BYTES).max(head.len() as u64);
    let mut tail = read_range(&mut file, tail_from, len - tail_from).map_err(|e| e.to_string())?;
    // A tail that starts mid-line would parse half a value.
    if tail_from > 0 && let Some(nl) = tail.iter().position(|&b| b == b'\n') {
        tail.drain(..=nl);
    } else if tail_from > 0 {
        tail.clear();
    }
    Ok(scan_text(&head, &tail, cancel))
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Reads Prusa's binary G-code: the thumbnail and metadata blocks that come
/// before the G-code blocks. Blocks that cannot be read are skipped.
fn scan_bgcode(file: &mut std::fs::File, len: u64, cancel: &CancelToken) -> Scan {
    let mut facts = Facts::default();
    let mut raw_pictures: Vec<(u64, Vec<u8>)> = Vec::new();
    let _ = (|| -> Option<()> {
        let header = read_range(file, 0, 10).ok().filter(|h| h.len() == 10)?;
        let crc = if u16_at(&header, 8) == 1 { 4 } else { 0 };
        let mut pos = 10u64;
        for _ in 0..BGCODE_MAX_BLOCKS {
            if cancel.is_cancelled() {
                return None;
            }
            let h = read_range(file, pos, 12).ok()?;
            if h.len() < 8 {
                return None;
            }
            let (kind, compression, raw_len) = (u16_at(&h, 0), u16_at(&h, 2), u64::from(u32_at(&h, 4)));
            let (header_len, stored) = if compression == 0 {
                (8, raw_len)
            } else {
                if h.len() < 12 {
                    return None;
                }
                (12, u64::from(u32_at(&h, 8)))
            };
            // The G-code itself follows the metadata; nothing after it is read.
            if kind == 1 {
                return None;
            }
            let params = if kind == 5 { 6 } else { 2 };
            let body_at = pos + header_len + params;
            let next = body_at + stored + crc;
            if next > len || stored > BGCODE_MAX_BLOCK_BYTES || raw_len > BGCODE_MAX_BLOCK_BYTES {
                return None;
            }
            match kind {
                0 | 2 | 3 | 4 | 5 => {
                    let p = read_range(file, pos + header_len, params).ok()?;
                    let body = read_range(file, body_at, stored).ok()?;
                    let body = match compression {
                        0 => Some(body),
                        1 => {
                            let mut out = Vec::new();
                            flate2::read::ZlibDecoder::new(&body[..])
                                .take(BGCODE_MAX_BLOCK_BYTES)
                                .read_to_end(&mut out)
                                .ok()
                                .map(|_| out)
                        }
                        _ => None,
                    };
                    if let Some(body) = body {
                        if kind == 5 && p.len() == 6 {
                            let (w, h) = (u64::from(u16_at(&p, 2)), u64::from(u16_at(&p, 4)));
                            raw_pictures.push((w * h, body));
                        } else if kind != 5 {
                            for line in String::from_utf8_lossy(&body).lines().take(10_000) {
                                if let Some((k, v)) = line.split_once('=') {
                                    facts.set(k, v);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            pos = next;
        }
        None
    })();
    raw_pictures.sort_by_key(|(area, _)| std::cmp::Reverse(*area));
    let picture = raw_pictures.iter().find_map(|(_, bytes)| decode_picture(bytes));
    Scan { picture, info: facts.into_info() }
}

/// A G-code file shown with its picture.
pub struct State {
    pub handle: cosmic::widget::image::Handle,
    pub dims: Dimensions,
    pub info: String,
}

/// What a G-code file previews as.
pub enum Loaded {
    Picture(State),
    /// No picture in the file: the head of the file as text.
    Text(text::State),
}

pub fn load(path: &Path) -> Result<Loaded, String> {
    let scan = scan_file(path, &CancelToken::default())?;
    if let Some(img) = scan.picture {
        return Ok(Loaded::Picture(State {
            handle: crate::viewers::image::to_handle(&img),
            dims: Dimensions { width: img.width(), height: img.height() },
            info: scan.info.line(),
        }));
    }
    head_text(path).map(Loaded::Text)
}

/// The first `MAX_READ_BYTES` of the file as text, however large the file is.
fn head_text(path: &Path) -> Result<text::State, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let buf = read_range(&mut file, 0, text::MAX_READ_BYTES as u64).map_err(|e| e.to_string())?;
    let content = match std::str::from_utf8(&buf) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&buf[..e.valid_up_to()]).unwrap_or(""),
    };
    if content.is_empty() {
        return Err("not a text file".to_string());
    }
    Ok(text::State { content: content.to_string(), truncated: len > text::MAX_READ_BYTES as u64 })
}

/// The picture for a thumbnail: the embedded one, as is.
pub fn thumbnail_picture(path: &Path, cancel: &CancelToken) -> Result<DynamicImage, String> {
    scan_file(path, cancel)?
        .picture
        .ok_or_else(|| "no picture in this G-code".to_string())
}

#[cfg(test)]
#[path = "gcode_tests.rs"]
mod tests;
