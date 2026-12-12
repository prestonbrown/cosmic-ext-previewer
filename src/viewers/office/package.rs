// SPDX-License-Identifier: GPL-3.0-only

//! Bounded access to the zip package inside OOXML and ODF files: a size cap
//! on the file, on every inflated entry and on the package as a whole, plus a
//! reader that gives up once the load is cancelled or out of time.

use crate::viewers::load::CancelToken;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

/// Largest office file opened.
pub const MAX_FILE_BYTES: u64 = 200 * 1000 * 1000;
/// Most entries a package may list.
pub const MAX_ENTRIES: usize = 20_000;
/// Largest inflated entry read into memory.
pub const MAX_ENTRY_BYTES: u64 = 64 << 20;
/// Most inflated bytes read into memory from one package.
pub const MAX_TOTAL_BYTES: u64 = 256 << 20;
/// Largest side of a picture decoded from a package.
pub const MAX_PICTURE_SIDE: u32 = 4096;

/// When a load must stop: its cancel token, or a wall-clock deadline.
#[derive(Clone, Debug)]
pub struct Budget {
    pub cancel: CancelToken,
    pub deadline: Instant,
}

impl Budget {
    pub fn new(cancel: CancelToken, limit: std::time::Duration) -> Self {
        Self {
            cancel,
            deadline: Instant::now() + limit,
        }
    }

    /// The reason to stop, once there is one.
    pub fn check(&self) -> Result<(), String> {
        if self.cancel.is_cancelled() {
            Err("cancelled".to_string())
        } else if Instant::now() >= self.deadline {
            Err("took too long to read".to_string())
        } else {
            Ok(())
        }
    }
}

/// A reader that fails every call once its budget runs out, so a parser
/// working through a decompression bomb stops at the next read.
pub struct Guarded<R> {
    inner: R,
    budget: Budget,
}

impl<R> Guarded<R> {
    pub fn new(inner: R, budget: Budget) -> Self {
        Self { inner, budget }
    }
}

impl<R: Read> Read for Guarded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.budget.check().map_err(io::Error::other)?;
        self.inner.read(buf)
    }
}

impl<R: Seek> Seek for Guarded<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.budget.check().map_err(io::Error::other)?;
        self.inner.seek(pos)
    }
}

pub type FileReader = Guarded<BufReader<File>>;

/// Opens `path` for reading under `budget`, refusing files over the size cap.
pub fn open_file(path: &Path, budget: &Budget) -> Result<FileReader, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    if len > MAX_FILE_BYTES {
        return Err(format!(
            "file is larger than {}",
            crate::viewers::info::human_size(MAX_FILE_BYTES)
        ));
    }
    Ok(Guarded::new(BufReader::new(file), budget.clone()))
}

pub struct Package {
    zip: zip::ZipArchive<FileReader>,
    budget: Budget,
    read: u64,
}

impl Package {
    pub fn open(path: &Path, budget: &Budget) -> Result<Self, String> {
        let reader = open_file(path, budget)?;
        let zip = zip::ZipArchive::new(reader).map_err(|_| "not a valid office file".to_string())?;
        if zip.len() > MAX_ENTRIES {
            return Err(format!("package lists more than {MAX_ENTRIES} entries"));
        }
        Ok(Self {
            zip,
            budget: budget.clone(),
            read: 0,
        })
    }

    pub fn names(&self) -> Vec<String> {
        self.zip
            .file_names()
            .filter_map(|n| n.ok().map(|n| n.into_owned()))
            .collect()
    }

    pub fn has(&self, name: &str) -> bool {
        self.zip.index_for_name(name).is_some()
    }

    /// Inflated bytes of `name`, at most `cap` (and `MAX_ENTRY_BYTES`) of
    /// them; `None` when the package has no such entry.
    pub fn read_capped(&mut self, name: &str, cap: u64) -> Result<Option<Vec<u8>>, String> {
        let cap = cap.min(MAX_ENTRY_BYTES);
        let entry = match self.zip.by_name(name) {
            Ok(e) => e,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(format!("cannot read {name}: {e}")),
        };
        if entry.size() > cap {
            return Err(format!("{name} is too large"));
        }
        let mut data = Vec::new();
        entry
            .take(cap + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("cannot read {name}: {e}"))?;
        if data.len() as u64 > cap {
            return Err(format!("{name} is too large"));
        }
        self.read += data.len() as u64;
        if self.read > MAX_TOTAL_BYTES {
            return Err("package is too large".to_string());
        }
        self.budget.check()?;
        Ok(Some(data))
    }

    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, String> {
        self.read_capped(name, MAX_ENTRY_BYTES)
    }

    /// A streaming reader over `name`, for parsers that never hold the whole
    /// entry; the budget still bounds how long it runs.
    pub fn stream(&mut self, name: &str) -> Result<Option<zip::read::ZipFile<'_, FileReader>>, String> {
        match self.zip.by_name(name) {
            Ok(e) => Ok(Some(e)),
            Err(zip::result::ZipError::FileNotFound) => Ok(None),
            Err(e) => Err(format!("cannot read {name}: {e}")),
        }
    }

    /// Decodes the picture at `name`, refusing ones over `MAX_PICTURE_SIDE`.
    pub fn picture(&mut self, name: &str) -> Result<Option<image::DynamicImage>, String> {
        let Some(bytes) = self.read_capped(name, 32 << 20)? else {
            return Ok(None);
        };
        decode_picture(&bytes).map(Some).map_err(|e| format!("{name}: {e}"))
    }
}

/// Inflates every entry `wanted` picks, without keeping it, and fails when
/// one is over `MAX_ENTRY_BYTES` or all of them over `MAX_TOTAL_BYTES`. Run
/// before handing the file to a parser that reads those entries whole.
pub fn check_inflated_sizes(
    path: &Path,
    budget: &Budget,
    wanted: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let mut pkg = Package::open(path, budget)?;
    let mut total = 0u64;
    for i in 0..pkg.zip.len() {
        let entry = pkg
            .zip
            .by_index(i)
            .map_err(|_| "not a valid office file".to_string())?;
        let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
        if !wanted(&name) {
            continue;
        }
        if entry.size() > MAX_ENTRY_BYTES {
            return Err(format!("{name} is too large"));
        }
        let n = io::copy(&mut entry.take(MAX_ENTRY_BYTES + 1), &mut io::sink())
            .map_err(|e| format!("cannot read {name}: {e}"))?;
        if n > MAX_ENTRY_BYTES {
            return Err(format!("{name} is too large"));
        }
        total += n;
        if total > MAX_TOTAL_BYTES {
            return Err("package is too large".to_string());
        }
    }
    Ok(())
}

pub fn decode_picture(bytes: &[u8]) -> Result<image::DynamicImage, String> {
    let mut reader = image::ImageReader::new(io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PICTURE_SIDE);
    limits.max_image_height = Some(MAX_PICTURE_SIDE);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

/// XML parsing options for package parts: no DTD (so no entity expansion)
/// and a node cap.
pub fn xml_options<'i>() -> roxmltree::ParsingOptions<'i> {
    roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: 8_000_000,
        ..roxmltree::ParsingOptions::default()
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::io::Write;

    /// A zip holding `entries`, deflated.
    pub fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    /// Writes `bytes` to a new file `name` in a fresh temp dir.
    pub fn write(name: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use std::time::Duration;

    fn budget() -> Budget {
        Budget::new(CancelToken::default(), Duration::from_secs(10))
    }

    #[test]
    fn an_entry_that_inflates_past_the_cap_is_refused() {
        let bomb = vec![b'a'; (MAX_ENTRY_BYTES + 1) as usize];
        let (_d, p) = write("bomb.docx", &zip_of(&[("word/document.xml", &bomb)]));
        let mut pkg = Package::open(&p, &budget()).unwrap();
        assert!(pkg.read("word/document.xml").unwrap_err().contains("too large"));
        let err = check_inflated_sizes(&p, &budget(), |_| true).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        assert!(check_inflated_sizes(&p, &budget(), |n| n != "word/document.xml").is_ok());
    }

    #[test]
    fn many_entries_that_add_up_past_the_total_are_refused() {
        let part = vec![b'a'; (MAX_ENTRY_BYTES / 2) as usize];
        let names: Vec<String> = (0..9).map(|i| format!("p{i}.xml")).collect();
        let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &part[..])).collect();
        let (_d, p) = write("many.xlsx", &zip_of(&entries));
        let err = check_inflated_sizes(&p, &budget(), |_| true).unwrap_err();
        assert_eq!(err, "package is too large");
    }

    #[test]
    fn a_cancelled_budget_stops_reads() {
        let (_d, p) = write("a.docx", &zip_of(&[("a.xml", b"<a/>")]));
        let b = budget();
        let mut pkg = Package::open(&p, &b).unwrap();
        b.cancel.cancel();
        assert!(pkg.read("a.xml").is_err());
    }

    #[test]
    fn a_missing_entry_is_none_and_garbage_is_an_error() {
        let (_d, p) = write("a.docx", &zip_of(&[("a.xml", b"<a/>")]));
        let mut pkg = Package::open(&p, &budget()).unwrap();
        assert_eq!(pkg.read("b.xml").unwrap(), None);
        assert_eq!(pkg.read("a.xml").unwrap().as_deref(), Some(&b"<a/>"[..]));
        let (_d2, junk) = write("junk.docx", b"PK\x03\x04 not really a zip");
        assert!(Package::open(&junk, &budget()).is_err());
    }

    #[test]
    fn xml_with_a_dtd_is_refused() {
        let lol = r#"<?xml version="1.0"?><!DOCTYPE l [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">]><l>&b;</l>"#;
        assert!(roxmltree::Document::parse_with_options(lol, xml_options()).is_err());
    }
}
