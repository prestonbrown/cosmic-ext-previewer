// SPDX-License-Identifier: GPL-3.0-only

//! The file a clipboard copy names: COSMIC Files offers `text/uri-list`
//! (`file://` URLs, `\r\n` after each) and `text/plain` (raw paths).

use std::path::PathBuf;

/// MIME types to read a copied file from, best first.
pub const PREFERRED_MIMES: [&str; 3] = ["text/uri-list", "text/plain;charset=utf-8", "text/plain"];

/// The first file named by clipboard data of type `mime`. Only `file://`
/// URIs and absolute paths count; anything else (copied text, remote URIs)
/// gives None.
pub fn first_path(mime: &str, data: &[u8]) -> Option<PathBuf> {
    let text = std::str::from_utf8(data).ok()?;
    let mut lines = text
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|l| !l.is_empty());
    match mime {
        // RFC 2483: one URI per line, `#` starts a comment line.
        "text/uri-list" => crate::dbus::uri_to_path(lines.find(|l| !l.starts_with('#'))?),
        "text/plain" | "text/plain;charset=utf-8" => {
            let line = lines.next()?;
            if line.starts_with('/') {
                Some(PathBuf::from(line))
            } else {
                crate::dbus::uri_to_path(line)
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_list_takes_first_of_several() {
        let data = b"file:///home/u/a.stl\r\nfile:///home/u/b.png\r\n";
        assert_eq!(
            first_path("text/uri-list", data),
            Some(PathBuf::from("/home/u/a.stl"))
        );
    }

    #[test]
    fn uri_list_decodes_spaces_and_percent_escapes() {
        let data = b"file:///home/u/My%20Parts/bracket%20%232%25.step\r\n";
        assert_eq!(
            first_path("text/uri-list", data),
            Some(PathBuf::from("/home/u/My Parts/bracket #2%.step"))
        );
    }

    #[test]
    fn uri_list_keeps_non_utf8_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let data = b"file:///tmp/caf%E9.txt\r\n";
        let got = first_path("text/uri-list", data).unwrap();
        assert_eq!(got.as_os_str().as_bytes(), b"/tmp/caf\xe9.txt");
    }

    #[test]
    fn uri_list_skips_comments_and_blank_lines() {
        let data = b"# copied\r\n\r\nfile:///srv/x.pdf\r\n";
        assert_eq!(
            first_path("text/uri-list", data),
            Some(PathBuf::from("/srv/x.pdf"))
        );
    }

    #[test]
    fn uri_list_without_trailing_newline() {
        assert_eq!(
            first_path("text/uri-list", b"file:///a/b.gif"),
            Some(PathBuf::from("/a/b.gif"))
        );
    }

    #[test]
    fn uri_list_rejects_remote_uris() {
        assert_eq!(first_path("text/uri-list", b"sftp://host/a.txt\r\n"), None);
        assert_eq!(first_path("text/uri-list", b"file://host/a.txt\r\n"), None);
    }

    #[test]
    fn plain_text_takes_first_absolute_path() {
        let data = b"/home/u/My Parts/a b.stl\r\n/home/u/c.stl";
        for mime in ["text/plain", "text/plain;charset=utf-8"] {
            assert_eq!(
                first_path(mime, data),
                Some(PathBuf::from("/home/u/My Parts/a b.stl")),
                "{mime}"
            );
        }
    }

    #[test]
    fn plain_text_accepts_a_file_uri() {
        assert_eq!(
            first_path("text/plain", b"file:///x/y%20z.png\n"),
            Some(PathBuf::from("/x/y z.png"))
        );
    }

    #[test]
    fn plain_text_that_is_not_a_path_is_ignored() {
        assert_eq!(first_path("text/plain", b"hello world"), None);
        assert_eq!(first_path("text/plain", b"relative/path.txt"), None);
        assert_eq!(first_path("text/plain", b""), None);
    }

    #[test]
    fn empty_uri_list_is_none() {
        assert_eq!(first_path("text/uri-list", b""), None);
        assert_eq!(first_path("text/uri-list", b"\r\n"), None);
    }

    #[test]
    fn other_mime_types_are_ignored() {
        assert_eq!(first_path("image/png", b"/a/b.png"), None);
    }
}
