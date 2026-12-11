use crate::registry::{Rank, Viewer};
use mime::Mime;
use std::io::{self, Read};
use std::path::Path;

pub const MAX_READ_BYTES: usize = 256 * 1024;
pub const MAX_FILE_BYTES: u64 = 8 * 1000 * 1000;

pub struct TextViewer;

impl Viewer for TextViewer {
    fn id(&self) -> &'static str {
        "text"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        let _ = path;
        if mime.type_() == mime::TEXT
            || matches!(
                mime.essence_str(),
                "application/json" | "application/xml" | "application/x-shellscript"
            )
        {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

#[derive(Debug, Clone)]
pub struct State {
    pub content: String,
    pub truncated: bool,
}

#[derive(Debug)]
pub enum TextLoad {
    TooLarge,
    Loaded(String),
    NotText,
}

pub fn load(path: &Path) -> io::Result<TextLoad> {
    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    if size > MAX_FILE_BYTES {
        return Ok(TextLoad::TooLarge);
    }
    if size == 0 {
        return Ok(TextLoad::NotText);
    }
    let cap = size.min(MAX_READ_BYTES as u64) as usize;
    let mut buf = vec![0u8; cap];
    let mut take = file.take(cap as u64);
    take.read_exact(&mut buf)?;
    let text = match std::str::from_utf8(&buf) {
        Ok(s) => s.to_string(),
        Err(e) => std::str::from_utf8(&buf[..e.valid_up_to()])
            .unwrap_or("")
            .to_string(),
    };
    Ok(if text.is_empty() {
        TextLoad::NotText
    } else {
        TextLoad::Loaded(text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path named `name` in a fresh folder, deleted when the folder drops.
    fn tmp(name: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(name);
        (d, p)
    }

    #[test]
    fn small_utf8_loads() {
        let (_dir, p) = tmp("a.txt");
        std::fs::write(&p, "hello").unwrap();
        assert!(matches!(load(&p), Ok(TextLoad::Loaded(s)) if s == "hello"));
    }

    #[test]
    fn empty_file_is_not_text() {
        let (_dir, p) = tmp("empty.txt");
        std::fs::write(&p, "").unwrap();
        assert!(matches!(load(&p), Ok(TextLoad::NotText)));
    }

    #[test]
    fn invalid_utf8_truncates_at_valid_prefix() {
        let (_dir, p) = tmp("bin.txt");
        std::fs::write(&p, b"abc\xFF\xFE").unwrap();
        assert!(matches!(load(&p), Ok(TextLoad::Loaded(s)) if s == "abc"));
    }

    #[test]
    fn oversize_file_rejected() {
        let (_dir, p) = tmp("big.txt");
        let big = vec![b'a'; 8 * 1000 * 1000 + 1];
        std::fs::write(&p, &big).unwrap();
        assert!(matches!(load(&p), Ok(TextLoad::TooLarge)));
    }

    #[test]
    fn read_cap_respected() {
        let (_dir, p) = tmp("cap.txt");
        std::fs::write(&p, vec![b'x'; 300 * 1024]).unwrap();
        match load(&p) {
            Ok(TextLoad::Loaded(s)) => assert_eq!(s.len(), MAX_READ_BYTES),
            other => panic!("expected Loaded, got {other:?}"),
        }
    }
}
