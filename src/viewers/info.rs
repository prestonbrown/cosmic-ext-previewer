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
    /// Why no richer preview exists, when a viewer tried and failed.
    pub reason: Option<String>,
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

pub fn gather(path: &Path) -> InfoData {
    let meta = std::fs::metadata(path).ok();
    let mime = mime_guess::from_path(path)
        .first_or_octet_stream()
        .essence_str()
        .to_string();
    InfoData {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        path: path.display().to_string(),
        mime,
        size: meta.as_ref().map(|m| m.len()),
        modified: meta.as_ref().and_then(|m| m.modified().ok()).map(fmt_time),
        created: meta.as_ref().and_then(|m| m.created().ok()).map(fmt_time),
        reason: None,
    }
}

pub fn load(path: &Path) -> InfoData {
    gather(path)
}

/// Info card for a file whose viewer failed, carrying the reason.
pub fn load_failed(path: &Path, reason: String) -> InfoData {
    InfoData {
        reason: Some(reason),
        ..gather(path)
    }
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
    fn load_failed_keeps_metadata_and_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let f = dir.join("bad.woff2");
        std::fs::write(&f, "xyz").unwrap();
        let data = load_failed(&f, "truncated".to_string());
        assert_eq!(data.reason.as_deref(), Some("truncated"));
        assert_eq!(data.size, Some(3));
        assert_eq!(gather(&f).reason, None);
    }
}
