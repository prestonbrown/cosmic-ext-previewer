// SPDX-License-Identifier: GPL-3.0-only

//! Archive listings: name, size and modified date for every entry, read from
//! headers only. Nothing is extracted and entry data is never decompressed
//! beyond what skipping to the next tar header needs.

use crate::registry::{Rank, Viewer};
use crate::viewers::info::{fmt_time, human_size};
use mime::Mime;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Entries kept for display; the rest are counted.
pub const MAX_ENTRIES: usize = 1000;
/// Longest entry name shown, in characters.
pub const MAX_NAME_CHARS: usize = 300;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Zip,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarZst,
    SevenZ,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub modified: Option<String>,
    pub is_dir: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub entries: Vec<Entry>,
    /// Entries seen, including those past `MAX_ENTRIES`.
    pub total: usize,
    /// Sum of uncompressed entry sizes as the headers declare them.
    pub total_size: u64,
    /// Set when a size or time budget ended the scan early, so `total` and
    /// `total_size` are lower bounds.
    pub partial: Option<String>,
}

/// "12 items, 3.4 MB uncompressed"; a scan that stopped early says "at
/// least".
pub fn summary(l: &Listing) -> String {
    let at_least = if l.partial.is_some() { "at least " } else { "" };
    let items = if l.total == 1 { "item" } else { "items" };
    format!(
        "{at_least}{} {items}, {at_least}{} uncompressed",
        l.total,
        human_size(l.total_size)
    )
}

/// "…and 25 more" under a capped listing.
pub fn more_line(l: &Listing) -> Option<String> {
    let hidden = l.total.saturating_sub(l.entries.len());
    (hidden > 0).then(|| format!("…and {hidden} more"))
}

/// Width of the size column, in logical pixels.
const SIZE_COLUMN: f32 = 70.0;
/// Width of the date column ("2026-12-12 15:07").
const DATE_COLUMN: f32 = 120.0;

/// The listing as a widget: a total line, then one row per entry with name,
/// size and modified date. Each entry takes one line: the name fills the
/// width the size and date columns leave and is ellipsized in the middle, so
/// both the start of the path and the file name stay visible.
pub fn view<'a, M: 'a>(
    l: &'a Listing,
    scroll_id: cosmic::iced::widget::Id,
) -> cosmic::Element<'a, M> {
    use cosmic::iced::Length;
    use cosmic::iced::alignment::Horizontal;
    use cosmic::iced::advanced::text::{Ellipsize, EllipsizeHeightLimit, Wrapping};
    use cosmic::widget;
    let spacing = cosmic::theme::spacing();
    let mut list = widget::column::with_capacity(l.entries.len() + 4).spacing(spacing.space_xxxs);
    list = list.push(widget::text::heading(summary(l)));
    if let Some(why) = &l.partial {
        list = list.push(widget::text(format!("Listing incomplete: {why}.")));
    }
    list = list.push(widget::divider::horizontal::light());
    for e in &l.entries {
        let size = if e.is_dir {
            String::new()
        } else {
            human_size(e.size)
        };
        list = list.push(
            widget::row::with_capacity(3)
                .spacing(spacing.space_m)
                .push(
                    widget::text(e.name.as_str())
                        .width(Length::Fill)
                        .wrapping(Wrapping::None)
                        .ellipsize(Ellipsize::Middle(EllipsizeHeightLimit::Lines(1))),
                )
                .push(
                    widget::text(size)
                        .width(Length::Fixed(SIZE_COLUMN))
                        .wrapping(Wrapping::None)
                        .align_x(Horizontal::Right),
                )
                .push(
                    widget::text(e.modified.as_deref().unwrap_or(""))
                        .width(Length::Fixed(DATE_COLUMN))
                        .wrapping(Wrapping::None),
                ),
        );
    }
    if let Some(more) = more_line(l) {
        list = list.push(widget::text(more));
    }
    widget::scrollable(widget::container(list).padding(spacing.space_xxs))
        .id(scroll_id)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

pub struct ArchiveViewer;

impl Viewer for ArchiveViewer {
    fn id(&self) -> &'static str {
        "archive"
    }
    fn supports(&self, _mime: &Mime, path: &Path) -> Rank {
        if kind_of(path).is_some() {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

/// The archive format named by the file's extension. Zip containers that
/// other viewers own (`.3mf`, `.docx`, `.xlsx`, `.odt`, `.epub`, ...) have
/// their own extensions and never match here.
pub fn kind_of(path: &Path) -> Option<Kind> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let ends = |suffixes: &[&str]| suffixes.iter().any(|s| name.ends_with(s));
    if ends(&[".tar.gz", ".tgz"]) {
        Some(Kind::TarGz)
    } else if ends(&[".tar.bz2", ".tbz2", ".tbz"]) {
        Some(Kind::TarBz2)
    } else if ends(&[".tar.xz", ".txz"]) {
        Some(Kind::TarXz)
    } else if ends(&[".tar.zst", ".tzst"]) {
        Some(Kind::TarZst)
    } else if ends(&[".tar"]) {
        Some(Kind::Tar)
    } else if ends(&[".zip"]) {
        Some(Kind::Zip)
    } else if ends(&[".7z"]) {
        Some(Kind::SevenZ)
    } else {
        None
    }
}

/// Decompressed bytes a tar scan may pull through a compressor before it
/// gives up and reports a partial listing.
const STREAM_BUDGET: u64 = if cfg!(test) { 4 << 20 } else { 512 << 20 };
/// Wall-clock budget for a tar scan.
const SCAN_TIME: Duration = Duration::from_secs(5);
/// Largest 7z header read; the header is the whole directory.
const MAX_7Z_HEADER: u64 = 64 * 1024 * 1024;

pub fn list(path: &Path, kind: Kind) -> Result<Listing, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    match kind {
        Kind::Zip => list_zip(file),
        Kind::SevenZ => list_7z(file),
        Kind::Tar => list_tar(Budget::new(file)),
        Kind::TarGz => list_tar(Budget::new(flate2::read::MultiGzDecoder::new(file))),
        Kind::TarBz2 => list_tar(Budget::new(bzip2::read::MultiBzDecoder::new(file))),
        Kind::TarXz => list_tar(Budget::new(lzma_rust2::XzReader::new(
            BufReader::new(file),
            true,
        ))),
        Kind::TarZst => {
            let dec = ruzstd::decoding::StreamingDecoder::new(BufReader::new(file))
                .map_err(|e| e.to_string())?;
            list_tar(Budget::new(dec))
        }
    }
}

/// Reader wrapper that fails with `TimedOut` once the byte or time budget is
/// spent, so a decompression bomb or a slow stream ends the scan instead of
/// hanging it.
struct Budget<R> {
    inner: R,
    left: u64,
    deadline: Instant,
}

impl<R> Budget<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            left: STREAM_BUDGET,
            deadline: Instant::now() + SCAN_TIME,
        }
    }
}

impl<R: Read> Read for Budget<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 || Instant::now() > self.deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "scan budget spent"));
        }
        let cap = buf.len().min(self.left as usize);
        let n = self.inner.read(&mut buf[..cap])?;
        self.left -= n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for Budget<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

fn clip_name(name: &str) -> String {
    let mut chars = name.chars();
    let head: String = chars.by_ref().take(MAX_NAME_CHARS).collect();
    if chars.next().is_some() {
        head + "…"
    } else {
        head
    }
}

fn push(listing: &mut Listing, entry: Entry) {
    listing.total += 1;
    listing.total_size = listing.total_size.saturating_add(entry.size);
    if listing.entries.len() < MAX_ENTRIES {
        listing.entries.push(Entry {
            name: clip_name(&entry.name),
            ..entry
        });
    }
}

fn list_zip(file: File) -> Result<Listing, String> {
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| e.to_string())?;
    let mut listing = Listing::default();
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i).map_err(|e| e.to_string())?;
        let modified = e.last_modified().map(|d| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                d.year(),
                d.month(),
                d.day(),
                d.hour(),
                d.minute()
            )
        });
        push(
            &mut listing,
            Entry {
                name: String::from_utf8_lossy(e.name_raw()).into_owned(),
                size: e.size(),
                modified,
                is_dir: e.is_dir(),
            },
        );
    }
    Ok(listing)
}

fn list_7z(mut file: File) -> Result<Listing, String> {
    // The start header names where the directory sits and how big it is;
    // refuse one that is larger than the file or the cap before the library
    // sizes buffers from it.
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let mut start = [0u8; 32];
    file.read_exact(&mut start)
        .map_err(|_| "not a 7z archive".to_string())?;
    if start[..6] != [b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C] {
        return Err("not a 7z archive".into());
    }
    let offset = u64::from_le_bytes(start[12..20].try_into().unwrap());
    let size = u64::from_le_bytes(start[20..28].try_into().unwrap());
    if size > MAX_7Z_HEADER || offset.saturating_add(size).saturating_add(32) > len {
        return Err("7z header is damaged or too large".into());
    }
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let archive =
        sevenz_rust2::Archive::read(&mut BufReader::new(file), &sevenz_rust2::Password::empty())
            .map_err(|e| e.to_string())?;
    let mut listing = Listing::default();
    for e in &archive.files {
        let modified = (e.last_modified_date() != sevenz_rust2::NtTime::default())
            .then(|| fmt_time(SystemTime::from(e.last_modified_date())));
        push(
            &mut listing,
            Entry {
                name: e.name().to_string(),
                size: e.size(),
                modified,
                is_dir: e.is_directory(),
            },
        );
    }
    Ok(listing)
}

fn list_tar<R: Read>(reader: R) -> Result<Listing, String> {
    let mut archive = tar::Archive::new(reader);
    let mut listing = Listing::default();
    let entries = archive.entries().map_err(|e| e.to_string())?;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                listing.partial = Some("scan stopped at its time or size limit".into());
                break;
            }
            Err(e) if listing.total > 0 => {
                listing.partial = Some(format!("archive ends early: {e}"));
                break;
            }
            Err(e) => return Err(e.to_string()),
        };
        let header = entry.header();
        let modified = header
            .mtime()
            .ok()
            .filter(|&t| t > 0)
            .map(|t| fmt_time(UNIX_EPOCH + Duration::from_secs(t)));
        push(
            &mut listing,
            Entry {
                name: String::from_utf8_lossy(&entry.path_bytes()).into_owned(),
                size: header.size().unwrap_or(0),
                modified,
                is_dir: header.entry_type().is_dir(),
            },
        );
    }
    if listing.total == 0 && listing.partial.is_none() {
        return Err("no entries found (not a tar archive?)".into());
    }
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/archive")
            .join(name)
    }

    fn mime_of(path: &Path) -> Mime {
        mime_guess::from_path(path).first_or_octet_stream()
    }

    fn rank(name: &str) -> Rank {
        let p = Path::new(name);
        ArchiveViewer.supports(&mime_of(p), p)
    }

    fn names(l: &Listing) -> Vec<&str> {
        l.entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn every_supported_format_lists_the_same_entries() {
        for f in [
            "sample.zip",
            "sample.tar",
            "sample.tar.gz",
            "sample.tar.bz2",
            "sample.tar.xz",
            "sample.tar.zst",
            "sample.7z",
        ] {
            let p = fixture(f);
            let kind = kind_of(&p).unwrap_or_else(|| panic!("{f} has no kind"));
            let l = list(&p, kind).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert_eq!(l.total, 4, "{f}");
            assert_eq!(l.total_size, 17, "{f}");
            assert!(l.partial.is_none(), "{f}");
            let mut n: Vec<_> = names(&l).iter().map(|s| s.trim_end_matches('/')).collect();
            n.sort();
            assert_eq!(
                n,
                ["proj", "proj/a.txt", "proj/dir", "proj/dir/b.txt"],
                "{f}"
            );
            let a = l
                .entries
                .iter()
                .find(|e| e.name.ends_with("a.txt"))
                .unwrap();
            assert_eq!(a.size, 5, "{f}");
            assert!(!a.is_dir, "{f}");
            assert!(
                a.modified.as_deref().is_some_and(|m| m.contains("2024-03")),
                "{f}: {:?}",
                a.modified
            );
            assert!(l.entries.iter().any(|e| e.is_dir), "{f}");
        }
    }

    #[test]
    fn the_total_line_counts_items_and_declared_size() {
        let l = list(&fixture("sample.zip"), Kind::Zip).unwrap();
        assert_eq!(summary(&l), "4 items, 17 B uncompressed");
        assert_eq!(more_line(&l), None);
        let partial = Listing {
            partial: Some("x".into()),
            total: 1,
            ..Listing::default()
        };
        assert_eq!(
            summary(&partial),
            "at least 1 item, at least 0 B uncompressed"
        );
    }

    #[test]
    fn a_capped_listing_says_how_many_are_hidden() {
        let l = Listing {
            entries: vec![
                Entry {
                    name: "a".into(),
                    size: 0,
                    modified: None,
                    is_dir: false
                };
                3
            ],
            total: 1010,
            ..Listing::default()
        };
        assert_eq!(more_line(&l).as_deref(), Some("…and 1007 more"));
    }

    #[test]
    fn extensions_pick_the_format() {
        assert_eq!(kind_of(Path::new("a.zip")), Some(Kind::Zip));
        assert_eq!(kind_of(Path::new("a.TAR.GZ")), Some(Kind::TarGz));
        assert_eq!(kind_of(Path::new("a.tgz")), Some(Kind::TarGz));
        assert_eq!(kind_of(Path::new("a.tbz2")), Some(Kind::TarBz2));
        assert_eq!(kind_of(Path::new("a.txz")), Some(Kind::TarXz));
        assert_eq!(kind_of(Path::new("a.tar.zst")), Some(Kind::TarZst));
        assert_eq!(kind_of(Path::new("a.7z")), Some(Kind::SevenZ));
        // A bare .gz or .xz is one compressed file, not a listing.
        assert_eq!(kind_of(Path::new("a.gz")), None);
        assert_eq!(kind_of(Path::new("a.xz")), None);
    }

    #[test]
    fn viewer_leaves_zip_based_documents_and_models_alone() {
        for f in [
            "part.3mf",
            "plate.gcode.3mf",
            "doc.docx",
            "sheet.xlsx",
            "slides.pptx",
            "note.odt",
            "calc.ods",
            "book.epub",
            "notes.md",
            "a.txt",
            "a.gz",
        ] {
            assert_eq!(rank(f), Rank::None, "{f}");
        }
        for f in ["a.zip", "a.tar", "a.tgz", "a.tar.xz", "a.7z"] {
            assert_eq!(rank(f), Rank::Preferred, "{f}");
        }
    }

    #[test]
    fn a_listing_is_capped_with_the_rest_counted() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("many.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for i in 0..(MAX_ENTRIES + 25) {
            z.start_file(format!("f{i}"), opts).unwrap();
            z.write_all(b"x").unwrap();
        }
        z.finish().unwrap();
        let l = list(&p, Kind::Zip).unwrap();
        assert_eq!(l.entries.len(), MAX_ENTRIES);
        assert_eq!(l.total, MAX_ENTRIES + 25);
        assert_eq!(l.total_size, (MAX_ENTRIES + 25) as u64);
    }

    #[test]
    fn a_zip_claiming_four_billion_entries_is_refused_quickly() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("lie.zip");
        // An end-of-central-directory record that claims 0xFFFF entries and
        // 2^32-1 directory bytes at offset 0, with nothing behind it.
        let mut eocd = Vec::new();
        eocd.extend_from_slice(b"PK\x05\x06");
        eocd.extend_from_slice(&[0, 0, 0, 0]);
        eocd.extend_from_slice(&0xFFFFu16.to_le_bytes());
        eocd.extend_from_slice(&0xFFFFu16.to_le_bytes());
        eocd.extend_from_slice(&u32::MAX.to_le_bytes());
        eocd.extend_from_slice(&0u32.to_le_bytes());
        eocd.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(&p, &eocd).unwrap();
        let started = std::time::Instant::now();
        assert!(list(&p, Kind::Zip).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn a_zip64_directory_claiming_two_to_the_32_entries_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("lie64.zip");
        let mut b = Vec::new();
        // zip64 EOCD record (offset 0), locator, then a classic EOCD that
        // defers to them; all claim 2^32 entries.
        b.extend_from_slice(b"PK\x06\x06");
        b.extend_from_slice(&44u64.to_le_bytes());
        b.extend_from_slice(&[45, 0, 45, 0]);
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&(1u64 << 32).to_le_bytes());
        b.extend_from_slice(&(1u64 << 32).to_le_bytes());
        b.extend_from_slice(&(1u64 << 40).to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(b"PK\x06\x07");
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(b"PK\x05\x06");
        b.extend_from_slice(&[0, 0, 0, 0]);
        b.extend_from_slice(&0xFFFFu16.to_le_bytes());
        b.extend_from_slice(&0xFFFFu16.to_le_bytes());
        b.extend_from_slice(&u32::MAX.to_le_bytes());
        b.extend_from_slice(&u32::MAX.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(&p, &b).unwrap();
        let started = std::time::Instant::now();
        assert!(list(&p, Kind::Zip).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    fn tar_header(name: &[u8], size: u64, typeflag: u8) -> [u8; 512] {
        let mut h = [0u8; 512];
        h[..name.len().min(100)].copy_from_slice(&name[..name.len().min(100)]);
        h[100..108].copy_from_slice(b"0000644\0");
        h[108..116].copy_from_slice(b"0000000\0");
        h[116..124].copy_from_slice(b"0000000\0");
        if size < 1 << 33 {
            h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        } else {
            // GNU base-256 size field for values the octal field cannot hold.
            h[124] = 0x80;
            h[128..136].copy_from_slice(&size.to_be_bytes());
        }
        h[136..148].copy_from_slice(b"00000000000\0");
        h[148..156].copy_from_slice(b"        ");
        h[156] = typeflag;
        h[257..263].copy_from_slice(b"ustar ");
        h[263..265].copy_from_slice(b" \0");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        h
    }

    #[test]
    fn a_tar_whose_long_name_claims_a_huge_size_stops_at_the_end_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("huge-name.tar");
        let mut b = Vec::new();
        b.extend_from_slice(&tar_header(b"././@LongLink", 1 << 40, b'L'));
        b.extend_from_slice(&[b'a'; 4096]);
        std::fs::write(&p, &b).unwrap();
        let started = std::time::Instant::now();
        let r = list(&p, Kind::Tar);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        // Either an error or an empty listing is fine; it must not hang or
        // allocate the claimed size.
        if let Ok(l) = r {
            assert_eq!(l.total, 0);
        }
    }

    #[test]
    fn a_tar_name_field_full_of_non_utf8_bytes_shows_lossy_text() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("odd.tar");
        let mut b = Vec::new();
        b.extend_from_slice(&tar_header(&[0xFF; 100], 3, b'0'));
        b.extend_from_slice(b"abc");
        b.resize(b.len() + 509, 0);
        b.extend_from_slice(&[0u8; 1024]);
        std::fs::write(&p, &b).unwrap();
        let l = list(&p, Kind::Tar).unwrap();
        assert_eq!(l.total, 1);
        assert_eq!(l.entries[0].size, 3);
    }

    #[test]
    fn a_gzip_tar_that_inflates_past_the_budget_lists_what_came_first() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bomb.tar.gz");
        let mut gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&p).unwrap(),
            flate2::Compression::fast(),
        );
        gz.write_all(&tar_header(b"first.bin", 64 << 20, b'0'))
            .unwrap();
        let zeros = vec![0u8; 1 << 20];
        for _ in 0..64 {
            gz.write_all(&zeros).unwrap();
        }
        gz.write_all(&tar_header(b"second.bin", 1, b'0')).unwrap();
        gz.finish().unwrap();
        let l = list(&p, Kind::TarGz).unwrap();
        assert_eq!(names(&l), ["first.bin"]);
        assert!(l.partial.is_some());
    }

    #[test]
    fn a_7z_whose_header_claims_more_than_the_file_holds_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("lie.7z");
        let mut b = vec![b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C, 0, 4, 0, 0, 0, 0];
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&(1u64 << 40).to_le_bytes());
        b.extend_from_slice(&[0u8; 4]);
        std::fs::write(&p, &b).unwrap();
        assert!(list(&p, Kind::SevenZ).is_err());
    }

    #[test]
    fn long_names_are_shortened_for_display() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("long.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        z.start_file("n".repeat(5000), zip::write::SimpleFileOptions::default())
            .unwrap();
        z.finish().unwrap();
        let l = list(&p, Kind::Zip).unwrap();
        assert_eq!(l.entries[0].name.chars().count(), MAX_NAME_CHARS + 1);
        assert!(l.entries[0].name.ends_with('…'));
    }

    #[test]
    fn a_truncated_gzip_tar_reports_what_it_read_or_fails() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("cut.tar.gz");
        let whole = std::fs::read(fixture("sample.tar.gz")).unwrap();
        std::fs::write(&p, &whole[..whole.len() / 2]).unwrap();
        // No panic; the listing is either an error or marked partial.
        if let Ok(l) = list(&p, Kind::TarGz) {
            assert!(l.partial.is_some() || l.total < 4);
        }
    }

    #[test]
    fn garbage_with_an_archive_extension_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        for (name, kind) in [
            ("x.zip", Kind::Zip),
            ("x.tar", Kind::Tar),
            ("x.tar.gz", Kind::TarGz),
            ("x.tar.bz2", Kind::TarBz2),
            ("x.tar.xz", Kind::TarXz),
            ("x.tar.zst", Kind::TarZst),
            ("x.7z", Kind::SevenZ),
        ] {
            let p = dir.path().join(name);
            std::fs::write(&p, b"this is not an archive at all, just some text\n").unwrap();
            assert!(list(&p, kind).is_err(), "{name}");
        }
    }
}
