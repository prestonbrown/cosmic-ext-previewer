use crate::registry::{Rank, Viewer};
use mime::Mime;
use std::path::Path;

pub struct InfoViewer;

impl Viewer for InfoViewer {
    fn id(&self) -> &'static str {
        "info"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        let _ = (mime, path);
        Rank::Fallback
    }
}

#[derive(Debug, Clone, Default)]
pub struct InfoData {
    pub name: String,
    pub path: String,
    pub mime: String,
    pub size: Option<u64>,
    pub modified: Option<String>,
    pub created: Option<String>,
    /// Why no richer preview exists, as the one line the card shows.
    pub problem: Option<&'static str>,
}

pub const NOT_FOUND: &str = "File not found";
pub const NOT_OPENED: &str = "This file could not be opened";
const NO_PERMISSION: &str = "No permission to open this file";
const PASSWORD: &str = "This file needs a password";
const TOO_LARGE: &str = "This file is too large to preview";
const NOTHING_TO_SHOW: &str = "Nothing to show in this file";
const NO_CODEC: &str = "A codec for this file is missing";
const NO_PLAYBACK: &str = "Cannot play audio or video";
const NO_PDF: &str = "Cannot open PDF files";
pub const NOT_CONVERTED: &str = "LibreOffice could not convert this file";

/// The card's line for a viewer's failure `reason`, which is a library's or
/// this program's technical text. An unrecognized one does not say whose fault it is.
fn failure_line(reason: &str) -> &'static str {
    for note in [
        crate::viewers::office::INSTALL_NOTE,
        crate::viewers::office::SANDBOX_NOTE,
        NOT_CONVERTED,
    ] {
        if reason == note {
            return note;
        }
    }
    let reason = reason.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| reason.contains(w));
    if has(&["permission denied"]) {
        NO_PERMISSION
    } else if has(&["passworderror"]) {
        PASSWORD
    } else if has(&["too large", "too many", "too much", "inflates past"]) {
        TOO_LARGE
    } else if has(&[
        "no embedded jpeg",
        "no drawable triangles",
        "no triangles",
        "no faces",
        "buffer not loaded",
        "buffer path not loaded",
    ]) {
        NOTHING_TO_SHOW
    } else if has(&["missing a plug-in", "missing plugin", "missing a plugin"]) {
        NO_CODEC
    } else if has(&["gstreamer unavailable", "audio sink", "could not start playback"]) {
        NO_PLAYBACK
    } else if has(&["loadlibraryerror", "libpdfium"]) {
        NO_PDF
    } else {
        NOT_OPENED
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1000.0 && unit < UNITS.len() - 1 {
        size /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

pub fn fmt_time(t: std::time::SystemTime) -> String {
    jiff::Zoned::try_from(t)
        .map(|z| z.strftime("%Y-%m-%d %H:%M").to_string())
        .ok()
        .unwrap_or_default()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

pub fn gather(path: &Path) -> InfoData {
    if matches!(path.try_exists(), Ok(false)) {
        return InfoData {
            name: file_name(path),
            problem: Some(NOT_FOUND),
            ..InfoData::default()
        };
    }
    let meta = std::fs::metadata(path).ok();
    let mime = crate::filetype::detect(path).essence_str().to_string();
    InfoData {
        name: file_name(path),
        path: path.display().to_string(),
        mime,
        size: meta.as_ref().map(|m| m.len()),
        modified: meta.as_ref().and_then(|m| m.modified().ok()).map(fmt_time),
        created: meta.as_ref().and_then(|m| m.created().ok()).map(fmt_time),
        problem: None,
    }
}

pub fn load(path: &Path) -> InfoData {
    gather(path)
}

/// Info card for a file whose viewer failed. The card says what is wrong in
/// a line; `reason` goes to the log.
pub fn load_failed(path: &Path, reason: String) -> InfoData {
    log_failure(path, &reason);
    let data = gather(path);
    InfoData {
        problem: data.problem.or(Some(failure_line(&reason))),
        ..data
    }
}

pub fn log_failure(path: &Path, reason: &str) {
    eprintln!(
        "cosmic-ext-previewer: {} {}: {reason}",
        jiff::Zoned::now().strftime("%Y-%m-%d %H:%M:%S%.3f"),
        path.display()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_size_units() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1000), "1.0 kB");
        assert_eq!(human_size(1_500_000), "1.5 MB");
        assert_eq!(human_size(3_000_000_000), "3.0 GB");
    }

    #[test]
    fn gather_reads_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let f = dir.join("hello.md");
        std::fs::write(&f, "# hi").unwrap();
        let data = gather(&f);
        assert_eq!(data.name, "hello.md");
        assert_eq!(data.mime, "text/markdown");
        assert_eq!(data.size, Some(4));
        assert!(data.modified.is_some());
    }

    #[test]
    fn a_file_that_fails_keeps_its_details_under_one_plain_line() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("bad.woff2");
        std::fs::write(&f, "xyz").unwrap();
        let data = load_failed(&f, "PdfiumLibraryInternalError( FormatError, )".to_string());
        assert_eq!(data.problem, Some("This file could not be opened"));
        assert_eq!(data.size, Some(3));
        assert_eq!(gather(&f).problem, None);
    }

    #[test]
    fn a_missing_file_says_so_and_has_no_details() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("gone.pdf");
        for data in [gather(&f), load_failed(&f, "No such file".to_string())] {
            assert_eq!(data.problem, Some("File not found"));
            assert_eq!(data.name, "gone.pdf");
            assert_eq!((data.mime.as_str(), data.size), ("", None));
        }
    }

    #[test]
    fn a_failure_that_is_not_damage_is_named_for_what_it_is() {
        for (reason, line) in [
            ("Permission denied (os error 13)", "No permission to open this file"),
            ("PdfiumLibraryInternalError( PasswordError, )", "This file needs a password"),
            ("file too large: 900000000", "This file is too large to preview"),
            ("SVGZ inflates past 64 MB", "This file is too large to preview"),
            ("no embedded JPEG preview", "Nothing to show in this file"),
            ("Your GStreamer installation is missing a plug-in.", "A codec for this file is missing"),
            ("GStreamer unavailable: init failed", "Cannot play audio or video"),
            ("Install LibreOffice for a full preview", "Install LibreOffice for a full preview"),
            ("LibreOffice could not convert this file", "LibreOffice could not convert this file"),
            ("invalid Zip archive: no central directory", "This file could not be opened"),
        ] {
            assert_eq!(failure_line(reason), line, "{reason}");
        }
    }
}
