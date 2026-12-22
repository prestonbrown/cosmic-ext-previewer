use crate::registry::{Rank, Viewer};
use mime::Mime;
use pdfium_render::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

pub struct PdfViewer;

pub const MIN_SCALE: f32 = 0.5;
pub const MAX_SCALE: f32 = 4.0;

/// How a page at scale 1.0 fills the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// The whole page in view.
    Page,
    /// The page as wide as the window, scrolling down its length.
    Width,
}

impl Fit {
    /// The other fit, for the `f` key.
    pub fn toggled(self) -> Fit {
        match self {
            Fit::Page => Fit::Width,
            Fit::Width => Fit::Page,
        }
    }
}

/// The pdfium shared library embedded at compile time by build.rs (pinned
/// bblanchon/pdfium-binaries build). Compiled out on targets without a
/// prebuilt artifact; those fall back to binding a system libpdfium.
#[cfg(pdfium_embedded)]
const EMBEDDED_PDFIUM: &[u8] = include_bytes!(env!("COSMIC_EXT_PREVIEWER_PDFIUM_BLOB"));

/// Process-global Pdfium instance. pdfium-render seeds a global bindings
/// cell inside the first `Pdfium::new` and refuses every re-bind after that
/// (`PdfiumLibraryBindingsAlreadyInitialized`), so the library must be
/// initialized exactly once per process and shared by all page operations.
static PDFIUM: OnceLock<Mutex<Pdfium>> = OnceLock::new();
/// Serializes initialization so exactly one bindings box is ever created
/// (a raced, unused box would call FPDF_DestroyLibrary on drop and tear
/// down the winner's initialized library).
static PDFIUM_INIT: Mutex<()> = Mutex::new(());

/// Locks the global Pdfium, initializing it on first use. Failing to open
/// any library leaves the global unset so a later call can retry.
fn pdfium() -> Result<MutexGuard<'static, Pdfium>, String> {
    if PDFIUM.get().is_none() {
        let _init = PDFIUM_INIT
            .lock()
            .map_err(|_| "pdfium init lock poisoned".to_string())?;
        if PDFIUM.get().is_none() {
            let bindings = open_bindings()?;
            PDFIUM.get_or_init(|| Mutex::new(Pdfium::new(bindings)));
        }
    }
    PDFIUM
        .get()
        .expect("PDFIUM initialized")
        .lock()
        .map_err(|_| "pdfium lock poisoned".to_string())
}

fn open_bindings() -> Result<Box<dyn PdfiumLibraryBindings>, String> {
    #[cfg(pdfium_embedded)]
    {
        match extract_embedded_pdfium()
            .and_then(|path| Pdfium::bind_to_library(path).map_err(|e| e.to_string()))
        {
            Ok(bindings) => return Ok(bindings),
            Err(e) => eprintln!("bundled pdfium unavailable ({e}); trying system library"),
        }
    }
    Pdfium::bind_to_system_library().map_err(|e| e.to_string())
}

/// Writes the embedded library to the user cache dir (keyed by content hash
/// so pdfium upgrades replace cleanly) and returns its path.
#[cfg(pdfium_embedded)]
fn extract_embedded_pdfium() -> Result<PathBuf, String> {
    let dir = cache_dir()?.join("cosmic-ext-previewer");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!(
        "pdfium-{}{}",
        content_hash(EMBEDDED_PDFIUM),
        lib_ext()
    ));
    let len = EMBEDDED_PDFIUM.len() as u64;
    let current = std::fs::metadata(&path)
        .map(|m| m.len())
        .unwrap_or(u64::MAX);
    if current != len {
        let tmp = dir.join(format!("pdfium-{}{}.part", std::process::id(), lib_ext()));
        std::fs::write(&tmp, EMBEDDED_PDFIUM).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    }
    Ok(path)
}

#[cfg(pdfium_embedded)]
fn cache_dir() -> Result<PathBuf, String> {
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return Ok(PathBuf::from(xdg));
    }
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return Ok(PathBuf::from(home).join(".cache"));
    }
    std::env::temp_dir()
        .canonicalize()
        .map_err(|e| e.to_string())
}

#[cfg(pdfium_embedded)]
fn lib_ext() -> &'static str {
    if cfg!(target_os = "macos") {
        "dylib"
    } else if cfg!(target_os = "windows") {
        "dll"
    } else {
        "so"
    }
}

/// FNV-1a 64 (no hash dep needed just for a cache filename).
#[cfg(pdfium_embedded)]
fn content_hash(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

impl Viewer for PdfViewer {
    fn id(&self) -> &'static str {
        "pdf"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        if mime.essence_str() == "application/pdf"
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

pub fn page_count(path: &Path) -> Result<u32, String> {
    let pdfium = pdfium()?;
    let document = pdfium
        .load_pdf_from_file(path, None)
        .map_err(|e| e.to_string())?;
    u32::try_from(document.pages().len()).map_err(|_| "invalid page count".to_string())
}

/// Renders the zero-based `page` at the given scale factor into RGBA pixels.
pub fn render_page(path: &Path, page: u32, scale: f32) -> Result<(u32, u32, Vec<u8>), String> {
    let pdfium = pdfium()?;
    let document = pdfium
        .load_pdf_from_file(path, None)
        .map_err(|e| e.to_string())?;
    let index = PdfPageIndex::try_from(page).map_err(|_| format!("page out of range: {page}"))?;
    let page = document.pages().get(index).map_err(|e| e.to_string())?;
    let config = PdfRenderConfig::new().scale_page_by_factor(scale);
    let bitmap = page
        .render_with_config(&config)
        .map_err(|e| e.to_string())?;
    let rgba = bitmap.as_image().map_err(|e| e.to_string())?.into_rgba8();
    Ok((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// The largest render: a side and a pixel count.
const MAX_RENDER_SIDE: f32 = 8192.0;
const MAX_RENDER_PIXELS: f32 = 36_000_000.0;

/// The most pixels per point a page of `page` points is rendered at.
fn largest_factor(page: (f32, f32)) -> f32 {
    let (w, h) = (page.0.max(1.0), page.1.max(1.0));
    (MAX_RENDER_SIDE / w.max(h)).min((MAX_RENDER_PIXELS / (w * h)).sqrt())
}

/// The pixels per point at which a page of `page` points fills `area`
/// pixels as `fit` says.
fn fit_factor(page: (f32, f32), area: (u32, u32), fit: Fit) -> f32 {
    let across = area.0 as f32 / page.0.max(1.0);
    match fit {
        Fit::Page => across.min(area.1 as f32 / page.1.max(1.0)),
        Fit::Width => across,
    }
}

/// A page's pixels.
#[derive(Clone, Debug)]
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The zoom they show: less than asked for when the render was held to
    /// the largest size.
    pub zoom: f32,
}

/// Renders the zero-based `page` to fill `area` pixels: the whole page inside
/// it, or with its side margins trimmed as wide as it; `zoom` times that.
pub fn render_filling(
    path: &Path,
    page: u32,
    area: (u32, u32),
    fit: Fit,
    zoom: f32,
) -> Result<Rendered, String> {
    let size = page_points(path, page)?;
    let largest = largest_factor(size);
    let mut wanted = fit_factor(size, area, fit) * zoom;
    let mut factor = wanted.min(largest);
    let (mut width, mut height, mut rgba) = render_page(path, page, factor)?;
    if fit == Fit::Width {
        (width, height, rgba) = trim_side_margins(width, height, rgba);
        // What the trim took is made up by rendering larger.
        wanted = factor * area.0 as f32 * zoom / width.max(1) as f32;
        let larger = wanted.min(largest);
        if larger > factor * 1.02 {
            factor = larger;
            drop(rgba);
            (width, height, rgba) = render_page(path, page, factor)?;
            (width, height, rgba) = trim_side_margins(width, height, rgba);
        }
    }
    let zoom = if wanted > largest {
        zoom * factor / wanted
    } else {
        zoom
    };
    Ok(Rendered {
        width,
        height,
        rgba,
        zoom,
    })
}

/// The page's size in points.
fn page_points(path: &Path, page: u32) -> Result<(f32, f32), String> {
    let pdfium = pdfium()?;
    let document = pdfium
        .load_pdf_from_file(path, None)
        .map_err(|e| e.to_string())?;
    let index = PdfPageIndex::try_from(page).map_err(|_| format!("page out of range: {page}"))?;
    let page = document.pages().get(index).map_err(|e| e.to_string())?;
    Ok((page.width().value, page.height().value))
}

/// Columns kept on each side of the ink when trimming page margins.
pub const MARGIN_KEEP_PX: u32 = 8;

/// `rgba` (a `w`×`h` page) with its blank left and right margins cut down to
/// `MARGIN_KEEP_PX`, so a width fit spends the window on the text. A blank
/// page comes back unchanged.
pub fn trim_side_margins(w: u32, h: u32, rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    let (wu, hu) = (w as usize, h as usize);
    if rgba.len() != wu * hu * 4 {
        return (w, h, rgba);
    }
    let blank_column = |x: usize| {
        (0..hu).all(|y| {
            let i = (y * wu + x) * 4;
            rgba[i..i + 3].iter().all(|&c| c >= 0xF0)
        })
    };
    let Some(first) = (0..wu).find(|&x| !blank_column(x)) else {
        return (w, h, rgba);
    };
    let last = (0..wu).rev().find(|&x| !blank_column(x)).unwrap_or(first);
    let keep = MARGIN_KEEP_PX as usize;
    let (left, right) = (first.saturating_sub(keep), (last + 1 + keep).min(wu));
    if left == 0 && right == wu {
        return (w, h, rgba);
    }
    let new_w = right - left;
    let mut out = Vec::with_capacity(new_w * hu * 4);
    for y in 0..hu {
        out.extend_from_slice(&rgba[(y * wu + left) * 4..(y * wu + right) * 4]);
    }
    (new_w as u32, h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `w`×`h` white page with black pixels in columns `ink`.
    fn page(w: u32, h: u32, ink: std::ops::Range<u32>) -> Vec<u8> {
        let mut px = vec![0xFF; (w * h * 4) as usize];
        for y in 0..h {
            for x in ink.clone() {
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 3].fill(0);
            }
        }
        px
    }

    #[test]
    fn trimming_keeps_the_ink_and_a_little_margin() {
        let (w, h, px) = trim_side_margins(100, 4, page(100, 4, 30..60));
        assert_eq!((w, h), (30 + 2 * MARGIN_KEEP_PX, 4));
        assert_eq!(px.len(), (w * h * 4) as usize);
        // The ink starts MARGIN_KEEP_PX in on every row.
        for y in 0..h {
            let row = &px[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
            let first_ink = row.chunks(4).position(|p| p[0] == 0).unwrap();
            assert_eq!(first_ink as u32, MARGIN_KEEP_PX);
        }
    }

    #[test]
    fn trimming_stops_at_the_page_edge() {
        let (w, _, _) = trim_side_margins(100, 2, page(100, 2, 2..97));
        assert_eq!(w, 100);
        let (w, _, _) = trim_side_margins(100, 2, page(100, 2, 0..50));
        assert_eq!(w, 50 + MARGIN_KEEP_PX);
    }

    #[test]
    fn a_blank_page_is_not_trimmed() {
        let (w, h, px) = trim_side_margins(40, 3, page(40, 3, 0..0));
        assert_eq!((w, h, px.len()), (40, 3, 40 * 3 * 4));
    }

    #[test]
    fn light_gray_counts_as_margin_and_darker_as_ink() {
        let mut px = page(20, 1, 0..0);
        px[5 * 4..5 * 4 + 3].fill(0xF0);
        px[12 * 4..12 * 4 + 3].fill(0xEF);
        let (w, _, _) = trim_side_margins(20, 1, px);
        assert_eq!(w, (12 + 1 + MARGIN_KEEP_PX).min(20) - (12 - MARGIN_KEEP_PX));
    }

    #[test]
    fn a_fit_fills_the_area_by_its_limiting_side() {
        // A small page grows, a large one shrinks.
        assert_eq!(fit_factor((200.0, 100.0), (800, 800), Fit::Page), 4.0);
        assert_eq!(fit_factor((200.0, 400.0), (800, 800), Fit::Page), 2.0);
        assert_eq!(fit_factor((1600.0, 800.0), (800, 800), Fit::Page), 0.5);
        assert_eq!(fit_factor((200.0, 400.0), (800, 800), Fit::Width), 4.0);
    }

    #[test]
    fn a_page_renders_at_the_size_of_the_area_it_fills() {
        require_pdfium();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.pdf");
        std::fs::write(&p, minimal_pdf()).unwrap();
        // The page is 200x100 points.
        let r = render_filling(&p, 0, (900, 900), Fit::Page, 1.0).expect("render");
        assert_eq!((r.width, r.height, r.zoom), (900, 450, 1.0));
        let r = render_filling(&p, 0, (900, 900), Fit::Page, 2.0).expect("render");
        assert_eq!((r.width, r.height, r.zoom), (1800, 900, 2.0));
    }

    #[test]
    fn a_render_held_to_the_largest_size_says_what_zoom_it_shows() {
        require_pdfium();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.pdf");
        std::fs::write(&p, minimal_pdf()).unwrap();
        // 4096 wide times 4 is twice the longest side of a render.
        let r = render_filling(&p, 0, (4096, 4096), Fit::Page, 4.0).expect("render");
        assert_eq!((r.width, r.height), (8192, 4096));
        assert!((r.zoom - 2.0).abs() < 0.001, "{}", r.zoom);
        let square = largest_factor((100.0, 100.0));
        assert!((square * 100.0).powi(2) <= 36_000_001.0, "{square}");
    }

    /// Builds a minimal valid one-page PDF, computing the xref table's byte
    /// offsets from the objects as they are written (robust against edits).
    fn minimal_pdf() -> Vec<u8> {
        let objects = [
            "1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n",
            "2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n",
            "3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj\n",
        ];
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n");
        let mut offsets = [0usize; 4];
        for (i, obj) in objects.iter().enumerate() {
            offsets[i + 1] = out.len();
            out.extend_from_slice(obj.as_bytes());
        }
        let xref_at = out.len();
        out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
        for offset in &offsets[1..] {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer<</Size 4/Root 1 0 R>>\nstartxref\n{xref_at}\n%%EOF").as_bytes(),
        );
        out
    }

    /// Fails the test when pdfium cannot be bound: these tests must run,
    /// never pass without rendering.
    fn require_pdfium() {
        if let Err(e) = pdfium() {
            panic!("pdfium unavailable (neither bundled nor system library binds): {e}");
        }
    }

    #[test]
    fn counts_and_renders_minimal_pdf() -> std::io::Result<()> {
        require_pdfium();
        let dir = tempfile::tempdir()?;
        let p = dir.path().join("t.pdf");
        std::fs::write(&p, minimal_pdf())?;
        assert_eq!(page_count(&p).unwrap_or_else(|e| panic!("{e}")), 1);
        let (w, h, rgba) = render_page(&p, 0, 1.0).expect("render");
        assert!(w > 0 && h > 0 && rgba.len() == (w * h * 4) as usize);
        Ok(())
    }

    /// Regression: pdfium-render seeds a global bindings cell on the first
    /// bind and refuses re-binds, so consecutive operations (the initial
    /// page_count + render, then page turns) must all go through the one
    /// process-global Pdfium instead of binding per call.
    #[test]
    fn repeated_operations_reuse_global_pdfium() -> std::io::Result<()> {
        require_pdfium();
        let dir = tempfile::tempdir()?;
        let p = dir.path().join("t.pdf");
        std::fs::write(&p, minimal_pdf())?;
        assert_eq!(page_count(&p).expect("first count"), 1);
        let _ = render_page(&p, 0, 2.0).expect("render after count");
        assert_eq!(page_count(&p).expect("second count"), 1);
        let _ = render_page(&p, 0, 1.0).expect("second render");
        Ok(())
    }

    #[test]
    fn supports_pdf_mime_and_extension() {
        let viewer = PdfViewer;
        let pdf_mime: mime::Mime = "application/pdf".parse().unwrap();
        assert_eq!(
            viewer.supports(&pdf_mime, Path::new("/x/t.pdf")),
            Rank::Preferred
        );
        // Extension claim must be case-insensitive and must fire even when
        // the sniffed mime is generic (octet-stream).
        let generic: mime::Mime = "application/octet-stream".parse().unwrap();
        assert_eq!(
            viewer.supports(&generic, Path::new("/x/t.PDF")),
            Rank::Preferred
        );
        assert_eq!(viewer.supports(&generic, Path::new("/x/t.png")), Rank::None);
        let text: mime::Mime = "text/plain".parse().unwrap();
        assert_eq!(viewer.supports(&text, Path::new("/x/t.txt")), Rank::None);
    }

    #[test]
    fn missing_file_reports_error() {
        let err = page_count(Path::new("/nonexistent/cv-pdf-test.pdf")).expect_err("must fail");
        assert!(!err.is_empty());
    }
}
