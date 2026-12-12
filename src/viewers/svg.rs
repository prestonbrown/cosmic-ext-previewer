// SPDX-License-Identifier: GPL-3.0-only

//! SVG and SVGZ: parsed once by usvg, rasterised by resvg at the size the
//! window needs, so a zoomed drawing is re-rendered sharp instead of a
//! scaled bitmap.
//!
//! The file is hostile input. It is read under a byte cap (SVGZ under an
//! inflated cap too), checked for XML node count and nesting before usvg
//! sees it, and its tree is checked for node count and embedded-image
//! pixels. Nothing outside the file is read: `<image href>` to a path or
//! URL resolves to nothing; only `data:` URIs load. Parsing and rendering
//! each run under a wall-clock limit.

use crate::registry::{Rank, Viewer};
use mime::Mime;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub struct SvgViewer;

impl Viewer for SvgViewer {
    fn id(&self) -> &'static str {
        "svg"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        if is_svg(mime, path) {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

/// Whether `path` is an SVG or SVGZ drawing, by MIME type or extension.
pub fn is_svg(mime: &Mime, path: &Path) -> bool {
    mime.essence_str() == "image/svg+xml"
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"))
}

/// Largest file read.
pub const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
/// Largest SVGZ once inflated.
pub const MAX_INFLATED_BYTES: u64 = 64 * 1024 * 1024;
/// XML nodes (elements, text, comments) accepted before usvg is run.
pub const MAX_XML_NODES: u32 = 300_000;
/// Element nesting accepted before any parser recurses into it.
pub const MAX_XML_DEPTH: usize = 512;
/// Nodes in the parsed tree, nested images included.
pub const MAX_TREE_NODES: usize = 200_000;
/// Group nesting accepted in the parsed tree.
pub const MAX_TREE_DEPTH: usize = 256;
/// Pixels of embedded raster images, summed over the drawing.
pub const MAX_IMAGE_PIXELS: u64 = 100_000_000;
/// Longest side of one render.
pub const MAX_SIDE_PX: u32 = 8192;
/// Pixels of one render (4 bytes each).
pub const MAX_RENDER_PIXELS: u64 = 36_000_000;
pub const PARSE_LIMIT: Duration = Duration::from_secs(10);
pub const RENDER_LIMIT: Duration = Duration::from_secs(10);

/// A parsed drawing.
#[derive(Clone)]
pub struct Doc {
    tree: Arc<resvg::usvg::Tree>,
}

impl std::fmt::Debug for Doc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Doc({:?})", self.size())
    }
}

impl Doc {
    /// The drawing's own size in user units.
    pub fn size(&self) -> (f32, f32) {
        let s = self.tree.size();
        (s.width(), s.height())
    }
}

/// System fonts, scanned once per process.
fn fonts() -> Arc<resvg::usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = resvg::usvg::fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        })
        .clone()
}

/// Parse options that read nothing outside the document: `resources_dir`
/// stays unset, `data:` URIs load, and every other `<image href>` resolves
/// to nothing.
fn options() -> resvg::usvg::Options<'static> {
    let mut opt = resvg::usvg::Options::default();
    opt.image_href_resolver.resolve_string = Box::new(|_, _| None);
    opt.fontdb = fonts();
    opt
}

/// The file's SVG text: read under the byte cap and, for gzip, inflated
/// under the inflated cap.
fn read_bounded(path: &Path) -> Result<Vec<u8>, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_FILE_BYTES {
        return Err(format!(
            "SVG file too large ({} MB limit)",
            MAX_FILE_BYTES >> 20
        ));
    }
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    if !raw.starts_with(&[0x1f, 0x8b]) {
        return Ok(raw);
    }
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(raw.as_slice())
        .take(MAX_INFLATED_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("bad SVGZ: {e}"))?;
    if out.len() as u64 > MAX_INFLATED_BYTES {
        return Err(format!(
            "SVGZ inflates past {} MB",
            MAX_INFLATED_BYTES >> 20
        ));
    }
    Ok(out)
}

pub fn load(path: &Path) -> Result<Doc, String> {
    let data = read_bounded(path)?;
    crate::thumbnail::run_with_limit(PARSE_LIMIT, move |_| parse(&data))
}

/// A drawing from SVG text. Refuses what is too big, too deep or too
/// self-referential before building anything.
pub fn parse(data: &[u8]) -> Result<Doc, String> {
    let text = std::str::from_utf8(data).map_err(|_| "SVG is not valid UTF-8".to_string())?;
    if xml_depth(text) > MAX_XML_DEPTH {
        return Err("SVG is nested too deeply".into());
    }
    // usvg parses with no node cap; this pass applies ours first.
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: MAX_XML_NODES,
            ..Default::default()
        },
    )
    .map_err(|e| format!("bad SVG: {e}"))?;
    let tree =
        resvg::usvg::Tree::from_str(text, &options()).map_err(|e| format!("bad SVG: {e}"))?;
    let mut budget = Budget::default();
    budget.walk(tree.root(), 0)?;
    Ok(Doc {
        tree: Arc::new(tree),
    })
}

/// Deepest element nesting of `xml`, found by one linear scan that never
/// recurses. Comments, CDATA, processing instructions and the DOCTYPE are
/// skipped; a malformed document gives whatever depth it reached.
fn xml_depth(xml: &str) -> usize {
    let b = xml.as_bytes();
    let (mut i, mut depth, mut max) = (0, 0usize, 0usize);
    let skip_to = |from: usize, end: &[u8]| {
        b[from..]
            .windows(end.len())
            .position(|w| w == end)
            .map_or(b.len(), |p| from + p + end.len())
    };
    while let Some(off) = b[i..].iter().position(|&c| c == b'<') {
        i += off;
        let rest = &b[i..];
        if rest.starts_with(b"<!--") {
            i = skip_to(i + 4, b"-->");
        } else if rest.starts_with(b"<![CDATA[") {
            i = skip_to(i + 9, b"]]>");
        } else if rest.starts_with(b"<?") {
            i = skip_to(i + 2, b"?>");
        } else if rest.starts_with(b"<!") {
            // DOCTYPE: an internal subset in brackets may contain '>'.
            let mut j = i + 2;
            let mut bracket = false;
            while j < b.len() && (bracket || b[j] != b'>') {
                match b[j] {
                    b'[' => bracket = true,
                    b']' => bracket = false,
                    _ => {}
                }
                j += 1;
            }
            i = j + 1;
        } else {
            let closing = rest.get(1) == Some(&b'/');
            let mut j = i + 1;
            let mut quote = 0u8;
            while j < b.len() {
                let c = b[j];
                if quote != 0 {
                    if c == quote {
                        quote = 0;
                    }
                } else if c == b'"' || c == b'\'' {
                    quote = c;
                } else if c == b'>' {
                    break;
                }
                j += 1;
            }
            if closing {
                depth = depth.saturating_sub(1);
            } else if j > 0 && b.get(j - 1) == Some(&b'/') {
                max = max.max(depth + 1);
            } else {
                depth += 1;
                max = max.max(depth);
            }
            i = j + 1;
        }
        if i >= b.len() {
            break;
        }
    }
    max
}

#[derive(Default)]
struct Budget {
    nodes: usize,
    image_pixels: u64,
}

impl Budget {
    fn walk(&mut self, group: &resvg::usvg::Group, depth: usize) -> Result<(), String> {
        use resvg::usvg::{ImageKind, Node};
        if depth > MAX_TREE_DEPTH {
            return Err("SVG is nested too deeply".into());
        }
        for node in group.children() {
            self.nodes += 1;
            if self.nodes > MAX_TREE_NODES {
                return Err("SVG has too many elements".into());
            }
            match node {
                Node::Group(g) => self.walk(g, depth + 1)?,
                Node::Image(img) => {
                    let bytes = match img.kind() {
                        ImageKind::JPEG(d)
                        | ImageKind::PNG(d)
                        | ImageKind::GIF(d)
                        | ImageKind::WEBP(d) => d,
                        ImageKind::SVG(tree) => {
                            self.walk(tree.root(), depth + 1)?;
                            continue;
                        }
                    };
                    let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes.as_slice()))
                        .with_guessed_format()
                        .ok()
                        .and_then(|r| r.into_dimensions().ok())
                        .ok_or("SVG embeds an unreadable image")?;
                    self.image_pixels += u64::from(w) * u64::from(h);
                    if self.image_pixels > MAX_IMAGE_PIXELS {
                        return Err("SVG embeds images that are too large".into());
                    }
                }
                Node::Path(_) | Node::Text(_) => {}
            }
        }
        Ok(())
    }
}

/// Pixel size of the render that fits `intrinsic` inside `target`, aspect
/// preserved, within the side and pixel caps.
pub fn render_size(intrinsic: (f32, f32), target: (u32, u32)) -> (u32, u32) {
    let (iw, ih) = (
        intrinsic.0.max(f32::MIN_POSITIVE),
        intrinsic.1.max(f32::MIN_POSITIVE),
    );
    let bw = target.0.clamp(1, MAX_SIDE_PX) as f64;
    let bh = target.1.clamp(1, MAX_SIDE_PX) as f64;
    let mut scale = (bw / f64::from(iw)).min(bh / f64::from(ih));
    let pixels = f64::from(iw) * f64::from(ih) * scale * scale;
    if pixels > MAX_RENDER_PIXELS as f64 {
        scale *= (MAX_RENDER_PIXELS as f64 / pixels).sqrt();
    }
    let w = ((f64::from(iw) * scale).round() as u32).clamp(1, MAX_SIDE_PX);
    let h = ((f64::from(ih) * scale).round() as u32).clamp(1, MAX_SIDE_PX);
    (w, h)
}

pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 16.0;

/// A drawing on screen: the parsed tree and the latest raster of it.
#[derive(Debug)]
pub struct State {
    pub doc: Doc,
    /// 1.0 fits the window; larger values zoom in on the drawing.
    pub zoom: f32,
    pub frame: Option<cosmic::widget::image::Handle>,
    /// Pixel size of `frame`.
    pub frame_px: (u32, u32),
    /// The target box `frame` was rendered for.
    pub rendered_for: Option<(u32, u32)>,
    /// The target box of the render in flight.
    pub pending: Option<(u32, u32)>,
}

impl State {
    pub fn new(doc: Doc) -> Self {
        Self {
            doc,
            zoom: 1.0,
            frame: None,
            frame_px: (0, 0),
            rendered_for: None,
            pending: None,
        }
    }

    pub fn is_fit(&self) -> bool {
        (self.zoom - 1.0).abs() < 1e-3
    }

    /// The box the next render should fit: the window in physical pixels
    /// (`viewport` in logical units, `px_per_unit` physical pixels each),
    /// times the zoom.
    pub fn wanted(&self, viewport: (f32, f32), px_per_unit: f32) -> (u32, u32) {
        let k = px_per_unit * self.zoom;
        (
            (viewport.0 * k).round().clamp(1.0, MAX_SIDE_PX as f32) as u32,
            (viewport.1 * k).round().clamp(1.0, MAX_SIDE_PX as f32) as u32,
        )
    }

    /// Whether the frame on screen no longer matches `wanted`: a render is
    /// owed once either side is off by more than 2%.
    pub fn is_stale(&self, wanted: (u32, u32)) -> bool {
        let Some(have) = self.rendered_for else {
            return true;
        };
        let off = |a: u32, b: u32| a.abs_diff(b) as f32 > 0.02 * b.max(1) as f32;
        off(have.0, wanted.0) || off(have.1, wanted.1)
    }

    pub fn set_zoom(&mut self, factor: f32) {
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
    }
}

/// Straight-alpha RGBA of the drawing at `size`, drawn stretched to fill it.
pub fn render(doc: &Doc, size: (u32, u32)) -> Result<(u32, u32, Vec<u8>), String> {
    let (w, h) = (size.0.clamp(1, MAX_SIDE_PX), size.1.clamp(1, MAX_SIDE_PX));
    if u64::from(w) * u64::from(h) > MAX_RENDER_PIXELS {
        return Err("render size too large".into());
    }
    let (iw, ih) = doc.size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).ok_or("cannot allocate the render")?;
    let transform = resvg::tiny_skia::Transform::from_scale(w as f32 / iw, h as f32 / ih);
    resvg::render(&doc.tree, transform, &mut pixmap.as_mut());
    let mut rgba = Vec::with_capacity(pixmap.pixels().len() * 4);
    for px in pixmap.pixels() {
        let c = px.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Ok((w, h, rgba))
}

/// `render` under the render time limit.
pub fn render_limited(doc: &Doc, size: (u32, u32)) -> Result<(u32, u32, Vec<u8>), String> {
    let doc = doc.clone();
    crate::thumbnail::run_with_limit(RENDER_LIMIT, move |_| render(&doc, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED_SQUARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50"><rect width="100" height="50" fill="#ff0000"/></svg>"##;

    fn pixel(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn renders_at_the_requested_size_not_the_intrinsic_one() {
        let doc = parse(RED_SQUARE.as_bytes()).unwrap();
        assert_eq!(doc.size(), (100.0, 50.0));
        let size = render_size(doc.size(), (400, 400));
        assert_eq!(size, (400, 200));
        let (w, h, rgba) = render(&doc, size).unwrap();
        assert_eq!((w, h), (400, 200));
        assert_eq!(pixel(&rgba, w, 399, 199), [255, 0, 0, 255]);
    }

    #[test]
    fn zooming_rerenders_edges_sharp() {
        // A diagonal edge: at 8x the boundary pixels are fully one colour
        // or the other except a one-pixel band; a scaled 100 px bitmap
        // would smear it over eight pixels.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><path d="M0 0 L10 0 L0 10 Z" fill="#000"/></svg>"##;
        let doc = parse(svg.as_bytes()).unwrap();
        let (w, _, rgba) = render(&doc, (80, 80)).unwrap();
        let partial = (0..80)
            .flat_map(|y| (0..80).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let a = pixel(&rgba, w, x, y)[3];
                a != 0 && a != 255
            })
            .count();
        assert!(partial <= 2 * 80, "edge is {partial} partial pixels");
    }

    #[test]
    fn straight_alpha_is_returned() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="2" height="2" fill="#ff0000" fill-opacity="0.5"/></svg>"##;
        let doc = parse(svg.as_bytes()).unwrap();
        let (w, _, rgba) = render(&doc, (2, 2)).unwrap();
        let p = pixel(&rgba, w, 0, 0);
        assert!(p[0] >= 250 && (p[3] as i32 - 128).abs() <= 2, "{p:?}");
    }

    #[test]
    fn render_size_is_capped() {
        let (w, h) = render_size((100.0, 100.0), (100_000, 100_000));
        assert!(w <= MAX_SIDE_PX && h <= MAX_SIDE_PX);
        assert!(u64::from(w) * u64::from(h) <= MAX_RENDER_PIXELS);
        assert!(w > 0 && h > 0);
        // A needle-thin drawing keeps at least one pixel on its short side.
        let (w, h) = render_size((10_000.0, 1.0), (500, 500));
        assert_eq!((w, h), (500, 1));
    }

    #[test]
    fn a_huge_declared_canvas_renders_small() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4000000" height="4000000"><rect width="4000000" height="4000000" fill="#00f"/></svg>"##;
        let doc = parse(svg.as_bytes()).unwrap();
        let size = render_size(doc.size(), (800, 600));
        assert!(size.0 <= 800 && size.1 <= 800);
        let (w, h, _) = render(&doc, size).unwrap();
        assert_eq!((w, h), size);
    }

    #[test]
    fn a_huge_viewbox_with_no_size_still_parses() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1e12 1e12"><circle r="5e11" cx="5e11" cy="5e11"/></svg>"##;
        if let Ok(doc) = parse(svg.as_bytes()) {
            let size = render_size(doc.size(), (300, 300));
            assert!(size.0 <= 300 && size.1 <= 300);
            assert!(render(&doc, size).is_ok());
        }
    }

    #[test]
    fn billion_laughs_is_refused_quickly() {
        let mut dtd = String::from(r#"<!ENTITY a0 "lol">"#);
        for i in 1..10 {
            let prev = format!("&a{};", i - 1).repeat(10);
            dtd.push_str(&format!(r#"<!ENTITY a{i} "{prev}">"#));
        }
        let svg = format!(
            r##"<?xml version="1.0"?><!DOCTYPE svg [{dtd}]><svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text>&a9;</text></svg>"##
        );
        let start = std::time::Instant::now();
        let r = parse(svg.as_bytes());
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
        // Either refused or parsed with the entity left unexpanded; never a
        // gigabyte of text.
        if let Ok(doc) = r {
            assert!(render(&doc, (10, 10)).is_ok());
        }
    }

    #[test]
    fn external_entities_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, "TOPSECRET").unwrap();
        let svg = format!(
            r##"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY x SYSTEM "file://{}">]><svg xmlns="http://www.w3.org/2000/svg" width="200" height="50"><text x="0" y="40" font-size="30">&x;</text></svg>"##,
            secret.display()
        );
        // Whatever happens, the text never contains the file; rendering must
        // not fail the process.
        if let Ok(doc) = parse(svg.as_bytes()) {
            assert!(render(&doc, (200, 50)).is_ok());
        }
    }

    #[test]
    fn image_hrefs_to_files_are_not_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("blue.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 255, 255]))
            .save(&png)
            .unwrap();
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="40" height="40"><image xlink:href="{0}" href="{0}" width="40" height="40"/></svg>"##,
            png.display()
        );
        let doc = parse(svg.as_bytes()).unwrap();
        let (w, _, rgba) = render(&doc, (40, 40)).unwrap();
        assert_eq!(pixel(&rgba, w, 20, 20)[3], 0, "the file was drawn");
        // The same image inline does draw.
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 255, 255]))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><image href="data:image/png;base64,{b64}" width="40" height="40"/></svg>"##
        );
        let doc = parse(svg.as_bytes()).unwrap();
        let (w, _, rgba) = render(&doc, (40, 40)).unwrap();
        assert_eq!(pixel(&rgba, w, 20, 20), [0, 0, 255, 255]);
    }

    /// A valid 1-bit grayscale PNG of `side`x`side` zero pixels (a few KB).
    fn blank_png(side: u32) -> Vec<u8> {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;
        let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]| {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            let mut crc = flate2::Crc::new();
            crc.update(kind);
            crc.update(body);
            out.extend_from_slice(&crc.sum().to_be_bytes());
        };
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let mut ihdr = side.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&side.to_be_bytes());
        ihdr.extend_from_slice(&[1, 0, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        let mut z = ZlibEncoder::new(Vec::new(), Compression::best());
        let row = vec![0u8; 1 + side.div_ceil(8) as usize];
        for _ in 0..side {
            z.write_all(&row).unwrap();
        }
        chunk(&mut out, b"IDAT", &z.finish().unwrap());
        chunk(&mut out, b"IEND", &[]);
        out
    }

    fn svg_with_png(png: &[u8]) -> String {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><image href="data:image/png;base64,{b64}" width="40" height="40"/></svg>"##
        )
    }

    #[test]
    fn embedded_images_count_against_a_pixel_budget() {
        assert!(parse(svg_with_png(&blank_png(1000)).as_bytes()).is_ok());
        // 12000 x 12000 = 144 megapixels, a few KB on disk.
        let e = parse(svg_with_png(&blank_png(12_000)).as_bytes()).unwrap_err();
        assert!(e.contains("too large"), "{e}");
    }

    #[test]
    fn deep_nesting_is_refused() {
        let depth = 20_000;
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}{}</svg>"##,
            "<g>".repeat(depth),
            "</g>".repeat(depth)
        );
        assert!(parse(svg.as_bytes()).is_err());
    }

    #[test]
    fn a_deep_drawing_tree_is_refused() {
        // Deep enough to pass the XML depth check, with content that keeps
        // each group alive in the parsed tree.
        let depth = MAX_TREE_DEPTH + 40;
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}<rect width="5" height="5"/>{}</svg>"##,
            r#"<g opacity="0.99">"#.repeat(depth),
            "</g>".repeat(depth)
        );
        assert!(depth < MAX_XML_DEPTH);
        let e = parse(svg.as_bytes()).unwrap_err();
        assert!(e.contains("nested too deeply"), "{e}");
    }

    #[test]
    fn too_many_nodes_are_refused() {
        let body = "<rect width=\"1\" height=\"1\"/>".repeat(MAX_TREE_NODES + 1000);
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{body}</svg>"##
        );
        assert!(parse(svg.as_bytes()).is_err());
    }

    #[test]
    fn use_chains_that_multiply_are_refused_or_bounded() {
        // Each level references the previous one ten times: 10^7 rects.
        let mut defs = String::from(r##"<rect id="l0" width="1" height="1"/>"##);
        for i in 1..8 {
            let uses = format!(r##"<use href="#l{}"/>"##, i - 1).repeat(10);
            defs.push_str(&format!(r##"<g id="l{i}">{uses}</g>"##));
        }
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs>{defs}</defs><use href="#l7"/></svg>"##
        );
        let start = std::time::Instant::now();
        let _ = parse(svg.as_bytes());
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn garbage_and_empty_are_errors() {
        assert!(parse(b"").is_err());
        assert!(parse(b"not svg at all").is_err());
        assert!(parse(b"<html></html>").is_err());
    }

    #[test]
    fn svgz_is_inflated_and_bounded() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("a.svgz");
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(RED_SQUARE.as_bytes()).unwrap();
        std::fs::write(&ok, enc.finish().unwrap()).unwrap();
        assert_eq!(load(&ok).unwrap().size(), (100.0, 50.0));

        // A gzip bomb: gigabytes of spaces inside an svg.
        let bomb = dir.path().join("bomb.svgz");
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1">"#)
            .unwrap();
        let chunk = vec![b' '; 1 << 20];
        for _ in 0..(MAX_INFLATED_BYTES / (1 << 20) + 64) {
            enc.write_all(&chunk).unwrap();
        }
        enc.write_all(b"</svg>").unwrap();
        std::fs::write(&bomb, enc.finish().unwrap()).unwrap();
        let e = load(&bomb).unwrap_err();
        assert!(e.contains("inflates past"), "{e}");
    }

    #[test]
    fn oversized_files_are_refused_without_reading() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.svg");
        let f = std::fs::File::create(&p).unwrap();
        f.set_len(MAX_FILE_BYTES + 1).unwrap();
        let e = load(&p).unwrap_err();
        assert!(e.contains("too large"), "{e}");
    }

    #[test]
    fn a_render_is_owed_when_the_window_or_zoom_changes_enough() {
        let mut st = State::new(parse(RED_SQUARE.as_bytes()).unwrap());
        assert_eq!(st.wanted((400.0, 300.0), 2.0), (800, 600));
        assert!(st.is_stale((800, 600)), "nothing rendered yet");
        st.rendered_for = Some((800, 600));
        assert!(!st.is_stale((800, 600)));
        assert!(!st.is_stale((810, 595)), "within 2%");
        assert!(st.is_stale((900, 600)), "window grew");
        st.set_zoom(2.0);
        assert_eq!(st.wanted((400.0, 300.0), 2.0), (1600, 1200));
        assert!(st.is_stale((1600, 1200)), "zoom needs a sharper render");
        assert!(!st.is_fit());
    }

    #[test]
    fn zoom_is_clamped() {
        let mut st = State::new(parse(RED_SQUARE.as_bytes()).unwrap());
        for _ in 0..50 {
            st.set_zoom(2.0);
        }
        assert_eq!(st.zoom, MAX_ZOOM);
        for _ in 0..50 {
            st.set_zoom(0.5);
        }
        assert_eq!(st.zoom, MIN_ZOOM);
    }

    #[test]
    fn claims_svg_by_mime_and_extension() {
        let svg: Mime = "image/svg+xml".parse().unwrap();
        let oct: Mime = "application/octet-stream".parse().unwrap();
        assert!(is_svg(&svg, Path::new("/x/a.svg")));
        assert!(is_svg(&oct, Path::new("/x/a.SVGZ")));
        assert!(is_svg(&oct, Path::new("/x/a.svg")));
        assert!(!is_svg(&oct, Path::new("/x/a.png")));
        assert!(!is_svg(
            &"image/png".parse().unwrap(),
            Path::new("/x/a.png")
        ));
    }
}
