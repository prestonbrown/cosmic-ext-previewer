// SPDX-License-Identifier: GPL-3.0-only

//! The page shape a document declares, read before LibreOffice has laid it
//! out, so the window can take the page's shape once.

use super::Kind;
use super::package::{Budget, Package, xml_options};
use crate::window_fit::{LETTER_ASPECT, SLIDE_ASPECT};
use std::io::Read;
use std::path::Path;

/// Longest spent reading a file for its page size.
pub const READ_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);
/// Most inflated bytes scanned for a Word document's page size, which sits
/// at the end of its body.
const MAX_DOCX_SCAN: u64 = 32 << 20;
/// Largest presentation.xml or styles.xml read for a page size.
const MAX_PART: u64 = 4 << 20;
/// Page sides outside this range, in millimetres, are not believed.
const SIDES_MM: std::ops::RangeInclusive<f32> = 10.0..=5000.0;
/// Widths over heights outside this range are not believed.
const ASPECTS: std::ops::RangeInclusive<f32> = 0.1..=10.0;

/// ISO A4, width over height.
pub const A4_ASPECT: f32 = 210.0 / 297.0;

/// Territories whose default paper is US Letter.
const LETTER_TERRITORIES: [&str; 14] = [
    "US", "CA", "MX", "PH", "CL", "CO", "VE", "CR", "GT", "PA", "SV", "DO", "PR", "NI",
];

/// The page width over height `path` declares, when it declares one that
/// is believable.
pub fn declared(path: &Path, kind: Kind, budget: &Budget) -> Option<f32> {
    if !kind.declares_page() {
        return None;
    }
    let mut pkg = Package::open(path, budget).ok()?;
    let mm = match kind {
        Kind::Docx => {
            let stream = pkg.stream("word/document.xml").ok()??;
            let tag = last_tag(stream.take(MAX_DOCX_SCAN), b"<w:pgSz")?;
            let (w, h) = (attribute(&tag, "w:w")?, attribute(&tag, "w:h")?);
            let (w, h) = (twips_mm(&w)?, twips_mm(&h)?);
            if attribute(&tag, "w:orient").as_deref() == Some("landscape") {
                (w.max(h), w.min(h))
            } else {
                (w, h)
            }
        }
        Kind::Pptx => {
            let xml = pkg.read_capped("ppt/presentation.xml", MAX_PART).ok()??;
            let tag = last_tag(&xml[..], b"<p:sldSz")?;
            (
                emu_mm(&attribute(&tag, "cx")?)?,
                emu_mm(&attribute(&tag, "cy")?)?,
            )
        }
        _ => {
            let xml = pkg.read_capped("styles.xml", MAX_PART).ok()??;
            odf_page(std::str::from_utf8(&xml).ok()?)?
        }
    };
    believable(mm)
}

/// The page shape to assume for `kind` when the file declares none: a
/// slide for presentations, otherwise the locale's paper.
pub fn assumed(kind: Kind) -> f32 {
    match kind {
        Kind::Pptx | Kind::Ppt | Kind::Odp => SLIDE_ASPECT,
        _ => locale_paper(&|name| std::env::var(name).ok()),
    }
}

/// The paper the locale prints on: the first of LC_ALL, LC_PAPER and LANG
/// that is set picks Letter for the territories that use it, A4 for
/// others, and Letter when it names no territory.
fn locale_paper(var: &dyn Fn(&str) -> Option<String>) -> f32 {
    let locale = ["LC_ALL", "LC_PAPER", "LANG"]
        .iter()
        .filter_map(|name| var(name))
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let territory = locale
        .split(['.', '@'])
        .next()
        .and_then(|lang| lang.split_once('_'))
        .map(|(_, territory)| territory.to_ascii_uppercase());
    match territory {
        Some(t) if !LETTER_TERRITORIES.contains(&t.as_str()) => A4_ASPECT,
        _ => LETTER_ASPECT,
    }
}

fn believable((w, h): (f32, f32)) -> Option<f32> {
    let aspect = w / h;
    (SIDES_MM.contains(&w) && SIDES_MM.contains(&h) && ASPECTS.contains(&aspect)).then_some(aspect)
}

/// The text of the last tag in `reader` that starts with `start`, up to
/// its closing `>`.
fn last_tag(mut reader: impl Read, start: &[u8]) -> Option<String> {
    // Tags are short; a tail this long always holds one cut by a chunk end.
    const KEEP: usize = 4096;
    let mut window: Vec<u8> = Vec::new();
    let mut found: Option<Vec<u8>> = None;
    let mut chunk = vec![0u8; 64 << 10];
    loop {
        let n = reader.read(&mut chunk).ok()?;
        let done = n == 0;
        window.extend_from_slice(&chunk[..n]);
        let mut from = 0;
        let mut complete_up_to = 0;
        while let Some(at) = find(&window[from..], start).map(|i| from + i) {
            match window[at..].iter().position(|&b| b == b'>') {
                Some(end) => {
                    found = Some(window[at..=at + end].to_vec());
                    from = at + end + 1;
                    complete_up_to = from;
                }
                None => break,
            }
        }
        if done {
            break;
        }
        let keep_from = complete_up_to.max(window.len().saturating_sub(KEEP));
        window.drain(..keep_from);
    }
    found.and_then(|tag| String::from_utf8(tag).ok())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The value of `name="…"` (or single-quoted) in `tag`.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(at) = rest.find(name) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + name.len()..].trim_start();
        rest = &rest[at + name.len()..];
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let Some(after) = after.strip_prefix('=') else {
            continue;
        };
        let after = after.trim_start();
        let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let value = &after[1..];
        return value.find(quote).map(|end| value[..end].to_string());
    }
    None
}

fn twips_mm(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().map(|t| t / 1440.0 * 25.4)
}

fn emu_mm(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().map(|e| e / 36_000.0)
}

/// An ODF length such as `21cm` or `8.5in`, in millimetres.
fn odf_length_mm(value: &str) -> Option<f32> {
    let value = value.trim();
    let split = value.find(|c: char| c.is_ascii_alphabetic())?;
    let number: f32 = value[..split].parse().ok()?;
    let per_unit = match &value[split..] {
        "mm" => 1.0,
        "cm" => 10.0,
        "in" => 25.4,
        "pt" => 25.4 / 72.0,
        "pc" => 25.4 / 6.0,
        "px" => 25.4 / 96.0,
        _ => return None,
    };
    Some(number * per_unit)
}

/// The page size of an ODF document's first master page, from its
/// styles.xml.
fn odf_page(styles: &str) -> Option<(f32, f32)> {
    const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
    const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
    let doc = roxmltree::Document::parse_with_options(styles, xml_options()).ok()?;
    let layout_name = doc
        .descendants()
        .find(|n| n.has_tag_name((STYLE, "master-page")))
        .and_then(|n| n.attribute((STYLE, "page-layout-name")));
    let layouts = doc
        .descendants()
        .filter(|n| n.has_tag_name((STYLE, "page-layout")));
    let size = |layout: roxmltree::Node| {
        let props = layout
            .children()
            .find(|n| n.has_tag_name((STYLE, "page-layout-properties")))?;
        Some((
            odf_length_mm(props.attribute((FO, "page-width"))?)?,
            odf_length_mm(props.attribute((FO, "page-height"))?)?,
        ))
    };
    let mut layouts = layouts.collect::<Vec<_>>();
    if let Some(name) = layout_name {
        layouts.sort_by_key(|n| n.attribute((STYLE, "name")) != Some(name));
    }
    layouts.into_iter().find_map(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewers::load::CancelToken;
    use std::time::Duration;

    fn sample(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/samples/office")
            .join(name)
    }

    fn budget() -> Budget {
        Budget::new(CancelToken::default(), Duration::from_secs(10))
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.002
    }

    #[test]
    fn each_format_gives_the_page_its_file_declares() {
        let cases = [
            ("workshop-plan.docx", Kind::Docx, A4_ASPECT),
            ("workshop-plan.odt", Kind::Odt, A4_ASPECT),
            ("kickoff.pptx", Kind::Pptx, 10_080_625.0 / 5_670_550.0),
            ("kickoff.odp", Kind::Odp, 28.0 / 15.75),
        ];
        for (name, kind, want) in cases {
            let got = declared(&sample(name), kind, &budget());
            assert!(
                got.is_some_and(|a| close(a, want)),
                "{name}: {got:?}, want {want}"
            );
        }
    }

    #[test]
    fn junk_and_binary_formats_declare_nothing() {
        let dir = std::env::temp_dir().join(format!("page-junk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let junk = dir.join("junk.docx");
        std::fs::write(&junk, b"PK\x03\x04 not really a zip").unwrap();
        for kind in [Kind::Docx, Kind::Odt, Kind::Pptx, Kind::Odp] {
            assert_eq!(declared(&junk, kind, &budget()), None);
        }
        assert_eq!(
            declared(&sample("budget.xlsx"), Kind::Docx, &budget()),
            None
        );
        assert_eq!(
            declared(&sample("workshop-plan.docx"), Kind::Doc, &budget()),
            None
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_body_section_wins_and_landscape_turns_the_page() {
        let xml = br#"<w:body><w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:p>
            <w:sectPr><w:pgSz w:orient="landscape" w:w="15840" w:h="12240"/></w:sectPr></w:body>"#;
        let tag = last_tag(&xml[..], b"<w:pgSz").unwrap();
        assert_eq!(attribute(&tag, "w:w").as_deref(), Some("15840"));
        assert_eq!(attribute(&tag, "w:orient").as_deref(), Some("landscape"));
        // A one-byte reader cuts the tag at every possible place.
        struct Trickle<'a>(&'a [u8]);
        impl Read for Trickle<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let Some((&b, rest)) = self.0.split_first() else {
                    return Ok(0);
                };
                buf[0] = b;
                self.0 = rest;
                Ok(1)
            }
        }
        assert_eq!(last_tag(Trickle(xml), b"<w:pgSz"), Some(tag));
    }

    #[test]
    fn absurd_sizes_are_not_believed() {
        assert_eq!(believable((210.0, 297.0)), Some(210.0 / 297.0));
        assert_eq!(believable((0.0, 297.0)), None);
        assert_eq!(believable((210.0, 0.0)), None);
        assert_eq!(believable((1e9, 297.0)), None);
        assert_eq!(believable((5.0, 297.0)), None);
        assert_eq!(believable((2000.0, 20.0)), None);
        assert_eq!(believable((f32::NAN, 297.0)), None);
        assert_eq!(odf_length_mm("8.5in"), Some(8.5 * 25.4));
        assert_eq!(odf_length_mm("21furlongs"), None);
        assert_eq!(odf_length_mm("cm"), None);
    }

    #[test]
    fn the_first_master_pages_layout_is_the_one_read() {
        let styles = r#"<office:document-styles
            xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
            xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
            xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">
            <office:automatic-styles>
              <style:page-layout style:name="pm1"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm"/></style:page-layout>
              <style:page-layout style:name="pm2"><style:page-layout-properties fo:page-width="11in" fo:page-height="8.5in"/></style:page-layout>
            </office:automatic-styles>
            <office:master-styles><style:master-page style:name="Standard" style:page-layout-name="pm2"/></office:master-styles>
            </office:document-styles>"#;
        assert_eq!(odf_page(styles), Some((11.0 * 25.4, 8.5 * 25.4)));
    }

    #[test]
    fn presentations_assume_a_slide_and_documents_paper() {
        for kind in [Kind::Pptx, Kind::Ppt, Kind::Odp] {
            assert_eq!(assumed(kind), SLIDE_ASPECT, "{kind:?}");
        }
        for kind in [Kind::Docx, Kind::Doc, Kind::Odt, Kind::Rtf] {
            assert!(
                [LETTER_ASPECT, A4_ASPECT].contains(&assumed(kind)),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn the_locale_picks_letter_or_a4() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            locale_paper(&env(&[("LANG", "en_US.UTF-8")])),
            LETTER_ASPECT
        );
        assert_eq!(locale_paper(&env(&[("LANG", "de_DE.UTF-8")])), A4_ASPECT);
        assert_eq!(
            locale_paper(&env(&[
                ("LC_PAPER", "en_GB.UTF-8"),
                ("LANG", "en_US.UTF-8")
            ])),
            A4_ASPECT
        );
        assert_eq!(
            locale_paper(&env(&[("LC_ALL", "es_MX.UTF-8"), ("LC_PAPER", "de_DE")])),
            LETTER_ASPECT
        );
        assert_eq!(locale_paper(&env(&[("LANG", "C.UTF-8")])), LETTER_ASPECT);
        assert_eq!(locale_paper(&env(&[])), LETTER_ASPECT);
        assert_eq!(
            locale_paper(&env(&[("LC_PAPER", ""), ("LANG", "fr_FR")])),
            A4_ASPECT
        );
    }
}
