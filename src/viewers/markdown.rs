// SPDX-License-Identifier: GPL-3.0-only

//! Rendered Markdown: headings, emphasis, lists, quotes, code blocks and
//! tables through iced's markdown widget. Links are drawn but never followed
//! and an image shows as its alt text.

use crate::registry::{Rank, Viewer};
pub use cosmic::widget::markdown::Item;
use cosmic::widget::markdown::{self, Uri};
use mime::Mime;
use std::path::Path;

/// Nesting (quotes, list levels, indentation) past which a document is not
/// rendered; the parser's output is a tree and a hostile file can make it
/// thousands of levels deep.
pub const MAX_DEPTH: usize = 32;

pub struct MarkdownViewer;

impl Viewer for MarkdownViewer {
    fn id(&self) -> &'static str {
        "markdown"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        let by_extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .is_some_and(|e| {
                matches!(
                    e.as_str(),
                    "md" | "markdown" | "mdown" | "mkd" | "mkdn" | "mdwn"
                )
            });
        if by_extension || mime.essence_str() == "text/markdown" {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

/// Whether the text nests blockquotes, lists or indentation deeper than
/// `MAX_DEPTH` on any line.
pub fn too_deep(text: &str) -> bool {
    text.lines().any(|line| line_depth(line) > MAX_DEPTH)
}

/// Nesting one line opens: leading `>` quote marks and list markers, plus a
/// level per four columns of indentation.
fn line_depth(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut columns = 0;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        columns += if bytes[i] == b'\t' { 4 } else { 1 };
        i += 1;
    }
    let mut depth = columns / 4;
    loop {
        match bytes.get(i) {
            Some(b'>') => i += 1,
            Some(b'-' | b'*' | b'+') if bytes.get(i + 1) == Some(&b' ') => i += 1,
            Some(b'0'..=b'9') => {
                let digits = bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count();
                let after = i + digits;
                if matches!(bytes.get(after), Some(b'.' | b')'))
                    && bytes.get(after + 1) == Some(&b' ')
                {
                    i = after + 1;
                } else {
                    break;
                }
            }
            _ => break,
        }
        depth += 1;
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
    }
    depth
}

/// The document as renderable blocks; `None` when it nests too deeply.
pub fn parse(text: &str) -> Option<Vec<Item>> {
    if too_deep(text) {
        return None;
    }
    Some(markdown::parse(text).collect())
}

/// The blocks as a widget. `on_link` receives the target of a clicked link;
/// the previewer maps it to a no-op so links are shown, never followed.
pub fn view<'a, M: 'a>(
    items: &'a [Item],
    on_link: impl Fn(Uri) -> M + 'a,
) -> cosmic::Element<'a, M> {
    let dark = cosmic::theme::is_dark();
    let mut style = markdown::Style::from_palette(if dark {
        cosmic::iced::theme::Palette::DARK
    } else {
        cosmic::iced::theme::Palette::LIGHT
    });
    style.link_color = cosmic::iced::Color::from(cosmic::theme::active().cosmic().accent_color());
    markdown::view(items, markdown::Settings::with_text_size(15, style)).map(on_link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Registry;

    fn rank(name: &str) -> Rank {
        let p = Path::new(name);
        MarkdownViewer.supports(&mime_guess::from_path(p).first_or_octet_stream(), p)
    }

    #[test]
    fn claims_markdown_extensions_only() {
        assert_eq!(rank("README.md"), Rank::Preferred);
        assert_eq!(rank("a.MARKDOWN"), Rank::Preferred);
        assert_eq!(rank("a.mdown"), Rank::Preferred);
        assert_eq!(rank("a.txt"), Rank::None);
        assert_eq!(rank("a.mdx.png"), Rank::None);
    }

    #[test]
    fn beats_the_plain_text_viewer_for_md_files() {
        let mut r = Registry::new();
        r.register(Box::new(MarkdownViewer));
        r.register(Box::new(crate::viewers::text::TextViewer));
        let p = Path::new("notes.md");
        let mime = mime_guess::from_path(p).first_or_octet_stream();
        assert_eq!(r.select(&mime, p).unwrap().0, "markdown");
        let p = Path::new("notes.txt");
        let mime = mime_guess::from_path(p).first_or_octet_stream();
        assert_eq!(r.select(&mime, p).unwrap().0, "text");
    }

    fn kinds(items: &[Item]) -> Vec<&'static str> {
        items
            .iter()
            .map(|i| match i {
                Item::Heading(..) => "heading",
                Item::Paragraph(_) => "paragraph",
                Item::CodeBlock { .. } => "code",
                Item::List { start: None, .. } => "ul",
                Item::List { .. } => "ol",
                Item::Quote(_) => "quote",
                Item::Rule => "rule",
                Item::Table { .. } => "table",
                Item::Image { .. } => "image",
            })
            .collect()
    }

    #[test]
    fn block_structure_becomes_items() {
        let src = "# Title\n\nSome *emphasis* and **bold**.\n\n- a\n- b\n\n1. one\n2. two\n\n> quoted\n\n```rust\nfn x() {}\n```\n\n---\n\n| h1 | h2 |\n|----|----|\n| 1  | 2  |\n";
        let items = parse(src).unwrap();
        assert_eq!(
            kinds(&items),
            [
                "heading",
                "paragraph",
                "ul",
                "ol",
                "quote",
                "code",
                "rule",
                "table"
            ]
        );
    }

    #[test]
    fn an_image_keeps_its_alt_text_and_loads_nothing() {
        let items = parse("![a cat](https://example.invalid/cat.png)\n").unwrap();
        let Some(Item::Image { alt, url, .. }) = items.first() else {
            panic!("{items:?}");
        };
        assert_eq!(url, "https://example.invalid/cat.png");
        let text: String = alt
            .spans(markdown::Style::from_palette(
                cosmic::iced::theme::Palette::DARK,
            ))
            .iter()
            .map(|s| s.text.to_string())
            .collect();
        assert_eq!(text, "a cat");
    }

    #[test]
    fn a_link_keeps_its_target_as_data() {
        let items = parse("see [docs](https://example.invalid/d)\n").unwrap();
        let Some(Item::Paragraph(text)) = items.first() else {
            panic!("{items:?}");
        };
        let spans = text.spans(markdown::Style::from_palette(
            cosmic::iced::theme::Palette::DARK,
        ));
        assert!(
            spans
                .iter()
                .any(|s| s.link.as_deref() == Some("https://example.invalid/d")
                    && s.text == "docs")
        );
    }

    #[test]
    fn ordinary_nesting_renders() {
        let src = "- a\n  - b\n    - c\n      - d\n\n> > > deep quote\n";
        assert!(!too_deep(src));
        assert!(parse(src).is_some());
    }

    #[test]
    fn hostile_nesting_is_refused_without_parsing() {
        for src in [
            ">".repeat(100_000),
            "> ".repeat(50_000),
            "- ".repeat(50_000),
            "1. ".repeat(50_000),
            format!("{}x", "  ".repeat(40_000)),
            "- a\n".to_string() + &" ".repeat(10_000) + "- b",
        ] {
            assert!(too_deep(&src), "{}", &src[..src.len().min(20)]);
            assert!(parse(&src).is_none());
        }
    }

    #[test]
    fn a_long_flat_document_is_not_too_deep() {
        let src = "- item\n".repeat(20_000) + &"> quote\n".repeat(5000);
        assert!(!too_deep(&src));
    }

    #[test]
    fn emphasis_nesting_does_not_crash() {
        let src = "*a ".repeat(60_000) + &"[b ".repeat(30_000);
        let _ = parse(&src);
    }
}
