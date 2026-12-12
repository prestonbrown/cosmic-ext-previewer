// SPDX-License-Identifier: GPL-3.0-only

//! Text with basic structure, read straight from DOCX and PPTX packages for
//! when LibreOffice is not there to lay the file out.

use super::package::{Package, xml_options};
use roxmltree::Node;
use std::collections::HashMap;

/// Blocks kept from one document, and characters across all of them.
pub const MAX_BLOCKS: usize = 3000;
pub const MAX_CHARS: usize = 300_000;
/// Slides read from one presentation.
pub const MAX_SLIDES: usize = 300;
/// Rows and columns kept from one table in a document.
const MAX_TABLE_ROWS: usize = 200;
const MAX_TABLE_COLS: usize = 20;
/// Inflated size of the main document part read.
const MAX_PART_BYTES: u64 = 48 << 20;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// Level 0 is a title, 1 to 6 headings.
    Heading(u8, String),
    Paragraph(String),
    /// Nesting level from 0, and the item's text.
    ListItem(u8, String),
    Table(Vec<Vec<String>>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub blocks: Vec<Block>,
    /// Set when the caps cut the document short.
    pub truncated: bool,
}

impl Document {
    fn push(&mut self, block: Block, chars: &mut usize) -> bool {
        if self.blocks.len() >= MAX_BLOCKS || *chars >= MAX_CHARS {
            self.truncated = true;
            return false;
        }
        *chars += match &block {
            Block::Heading(_, t) | Block::Paragraph(t) | Block::ListItem(_, t) => t.len(),
            Block::Table(rows) => rows.iter().flatten().map(String::len).sum(),
        };
        self.blocks.push(block);
        true
    }
}

fn w<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|n| n.has_tag_name((W, name)))
}

fn w_val<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute((W, "val"))
}

/// The text of a paragraph (or any run container): `w:t` runs, tabs and
/// breaks as spaces.
fn run_text(node: Node<'_, '_>) -> String {
    let mut out = String::new();
    for n in node.descendants() {
        if n.has_tag_name((W, "t")) {
            out.push_str(n.text().unwrap_or(""));
        } else if n.has_tag_name((W, "tab")) || n.has_tag_name((W, "br")) {
            out.push(' ');
        }
    }
    out
}

/// Heading level a style name means: "Title" is 0, "heading N" is N.
fn heading_level(style_name: &str) -> Option<u8> {
    let lower = style_name.to_ascii_lowercase();
    if lower == "title" {
        return Some(0);
    }
    let n = lower
        .strip_prefix("heading")?
        .trim()
        .parse::<u8>()
        .ok()?;
    (1..=9).contains(&n).then_some(n.min(6))
}

/// Style ids mapped to their names, from `word/styles.xml`. Ids are
/// localized ("berschrift1"); names keep the built-in English form.
fn style_names(pkg: &mut Package) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(Some(bytes)) = pkg.read_capped("word/styles.xml", 8 << 20) else {
        return map;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return map;
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(text, xml_options()) else {
        return map;
    };
    for style in doc.descendants().filter(|n| n.has_tag_name((W, "style"))) {
        if let (Some(id), Some(name)) = (
            style.attribute((W, "styleId")),
            w(style, "name").and_then(w_val),
        ) {
            map.insert(id.to_string(), name.to_string());
        }
    }
    map
}

fn paragraph_block(p: Node<'_, '_>, styles: &HashMap<String, String>) -> Option<Block> {
    let text = run_text(p).trim().to_string();
    if text.is_empty() {
        return None;
    }
    let ppr = w(p, "pPr");
    let style_id = ppr.and_then(|n| w(n, "pStyle")).and_then(w_val);
    let level = style_id
        .and_then(|id| heading_level(styles.get(id).map_or(id, String::as_str)))
        .or_else(|| {
            ppr.and_then(|n| w(n, "outlineLvl"))
                .and_then(w_val)
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|l| *l < 9)
                .map(|l| (l + 1).min(6))
        });
    if let Some(level) = level {
        return Some(Block::Heading(level, text));
    }
    if let Some(num) = ppr.and_then(|n| w(n, "numPr")) {
        let ilvl = w(num, "ilvl")
            .and_then(w_val)
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(0)
            .min(8);
        return Some(Block::ListItem(ilvl, text));
    }
    Some(Block::Paragraph(text))
}

fn table_block(tbl: Node<'_, '_>) -> Block {
    let rows = tbl
        .children()
        .filter(|n| n.has_tag_name((W, "tr")))
        .take(MAX_TABLE_ROWS)
        .map(|tr| {
            tr.children()
                .filter(|n| n.has_tag_name((W, "tc")))
                .take(MAX_TABLE_COLS)
                .map(|tc| {
                    let parts: Vec<String> = tc
                        .children()
                        .filter(|n| n.has_tag_name((W, "p")))
                        .map(|p| run_text(p).trim().to_string())
                        .filter(|t| !t.is_empty())
                        .collect();
                    super::sheet::clip(&parts.join(" "))
                })
                .collect()
        })
        .collect();
    Block::Table(rows)
}

/// Walks body-level content: paragraphs, tables, and the content controls
/// (`w:sdt`) that wrap either.
fn walk_body(
    node: Node<'_, '_>,
    styles: &HashMap<String, String>,
    doc: &mut Document,
    chars: &mut usize,
) -> bool {
    for child in node.children().filter(Node::is_element) {
        let block = if child.has_tag_name((W, "p")) {
            paragraph_block(child, styles)
        } else if child.has_tag_name((W, "tbl")) {
            Some(table_block(child))
        } else if child.has_tag_name((W, "sdt")) {
            if let Some(content) = w(child, "sdtContent")
                && !walk_body(content, styles, doc, chars)
            {
                return false;
            }
            None
        } else {
            None
        };
        if let Some(block) = block
            && !doc.push(block, chars)
        {
            return false;
        }
    }
    true
}

pub fn load_docx(pkg: &mut Package) -> Result<Document, String> {
    let bytes = pkg
        .read_capped("word/document.xml", MAX_PART_BYTES)?
        .ok_or("no word/document.xml in this file")?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "document is not UTF-8 XML")?;
    let xml = roxmltree::Document::parse_with_options(text, xml_options())
        .map_err(|e| format!("bad XML in the document: {e}"))?;
    let styles = style_names(pkg);
    let body = xml
        .descendants()
        .find(|n| n.has_tag_name((W, "body")))
        .ok_or("the document has no body")?;
    let mut doc = Document::default();
    let mut chars = 0;
    walk_body(body, &styles, &mut doc, &mut chars);
    Ok(doc)
}

/// Slide part names in slide-number order.
fn slide_parts(pkg: &Package) -> Vec<String> {
    let mut slides: Vec<(u32, String)> = pkg
        .names()
        .into_iter()
        .filter_map(|n| {
            let num = n
                .strip_prefix("ppt/slides/slide")?
                .strip_suffix(".xml")?
                .parse::<u32>()
                .ok()?;
            Some((num, n))
        })
        .collect();
    slides.sort();
    slides.into_iter().map(|(_, n)| n).collect()
}

/// Each slide's text: its title as a heading, then every other paragraph.
pub fn load_pptx(pkg: &mut Package) -> Result<Document, String> {
    let parts = slide_parts(pkg);
    if parts.is_empty() {
        return Err("no slides in this file".to_string());
    }
    let mut doc = Document::default();
    let mut chars = 0;
    for (i, part) in parts.iter().enumerate() {
        if i >= MAX_SLIDES {
            doc.truncated = true;
            break;
        }
        let Some(bytes) = pkg.read_capped(part, 16 << 20)? else {
            continue;
        };
        let text = std::str::from_utf8(&bytes).map_err(|_| format!("{part} is not UTF-8"))?;
        let xml = roxmltree::Document::parse_with_options(text, xml_options())
            .map_err(|e| format!("bad XML in {part}: {e}"))?;
        if !doc.push(Block::Heading(1, format!("Slide {}", i + 1)), &mut chars) {
            break;
        }
        for shape in xml.descendants().filter(|n| n.has_tag_name((P, "sp"))) {
            let is_title = shape
                .descendants()
                .find(|n| n.has_tag_name((P, "ph")))
                .and_then(|ph| ph.attribute("type"))
                .is_some_and(|t| t == "title" || t == "ctrTitle");
            for para in shape.descendants().filter(|n| n.has_tag_name((A, "p"))) {
                let line: String = para
                    .descendants()
                    .filter(|n| n.has_tag_name((A, "t")))
                    .filter_map(|n| n.text())
                    .collect();
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                let block = if is_title {
                    Block::Heading(2, line)
                } else {
                    Block::Paragraph(line)
                };
                if !doc.push(block, &mut chars) {
                    return Ok(doc);
                }
            }
        }
    }
    Ok(doc)
}
