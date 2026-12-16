//! What kind of file a path is, for choosing its viewer.

use mime::Mime;
use std::io::Read;
use std::path::Path;

/// Bytes read from the start of a file whose name does not settle its type.
const SNIFF_BYTES: usize = 8192;

/// The file's MIME type. The extension decides, except when it is missing or
/// unknown, or names two different formats (`.ts`): then the first bytes do,
/// and readable text becomes `text/plain` (`text/x-typescript` for `.ts`).
pub fn detect(path: &Path) -> Mime {
    let guess = mime_guess::from_path(path).first_or_octet_stream();
    let typescript_or_video = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ts"));
    if guess != mime::APPLICATION_OCTET_STREAM && !typescript_or_video {
        return guess;
    }
    match read_head(path) {
        Some(head) if looks_like_text(&head) => {
            if typescript_or_video {
                "text/x-typescript".parse().expect("valid MIME type")
            } else {
                mime::TEXT_PLAIN
            }
        }
        _ => guess,
    }
}

fn read_head(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut head = Vec::with_capacity(SNIFF_BYTES);
    file.take(SNIFF_BYTES as u64).read_to_end(&mut head).ok()?;
    Some(head)
}

/// UTF-8 with no NUL bytes; a character cut off at the end of `head` counts.
fn looks_like_text(head: &[u8]) -> bool {
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn extensionless_text_is_plain_text() {
        let d = tempfile::tempdir().unwrap();
        for name in ["deploy", "Dockerfile", "justfile", ".bashrc", "LICENSE"] {
            let p = file(&d, name, b"#!/bin/sh\necho hi\n");
            assert_eq!(detect(&p), mime::TEXT_PLAIN, "{name}");
        }
    }

    #[test]
    fn extensionless_binary_stays_unknown() {
        let d = tempfile::tempdir().unwrap();
        let p = file(&d, "blob", b"\x7fELF\x02\x01\x01\0\0\0");
        assert_eq!(detect(&p), mime::APPLICATION_OCTET_STREAM);
        let p = file(&d, "latin1", b"caf\xe9 au lait");
        assert_eq!(detect(&p), mime::APPLICATION_OCTET_STREAM);
    }

    #[test]
    fn a_character_cut_at_the_sniff_limit_is_still_text() {
        let d = tempfile::tempdir().unwrap();
        let mut bytes = vec![b'a'; SNIFF_BYTES - 1];
        bytes.extend_from_slice("é".as_bytes());
        let p = file(&d, "notes", &bytes);
        assert_eq!(detect(&p), mime::TEXT_PLAIN);
    }

    #[test]
    fn dot_ts_is_typescript_when_it_reads_as_text() {
        let d = tempfile::tempdir().unwrap();
        let code = file(&d, "app.ts", b"export const x: number = 1;\n");
        assert_eq!(detect(&code).essence_str(), "text/x-typescript");
        let upper = file(&d, "APP.TS", b"let y = 2;\n");
        assert_eq!(detect(&upper).essence_str(), "text/x-typescript");
        // An MPEG transport stream: 0x47 sync bytes and binary payload.
        let mut ts = vec![0x47, 0x40, 0x00, 0x10, 0x00];
        ts.resize(188, 0xff);
        let video = file(&d, "clip.ts", &ts);
        assert_eq!(detect(&video).type_(), mime::VIDEO);
    }

    #[test]
    fn a_known_extension_decides_without_reading() {
        // No such file: the extension alone answers.
        assert_eq!(detect(Path::new("/nonexistent/a.png")), mime::IMAGE_PNG);
        assert_eq!(
            detect(Path::new("/nonexistent/noext")),
            mime::APPLICATION_OCTET_STREAM
        );
    }
}
