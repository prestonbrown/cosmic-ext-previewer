// SPDX-License-Identifier: GPL-3.0-only

//! PDF viewer, driven on a private Xvfb display (see `common::Gui`).

use crate::common::Gui;
use std::path::Path;

/// A PDF with one blank page per MediaBox size (points).
fn write_pdf(path: &Path, pages: &[(u32, u32)]) {
    let first_page = 3;
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", first_page + i))
        .collect();
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!(
            "<</Type/Pages/Kids[{}]/Count {}>>",
            kids.join(" "),
            pages.len()
        ),
    ];
    for (w, h) in pages {
        objects.push(format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 {w} {h}]>>"));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj{body}endobj\n", i + 1).as_bytes());
    }
    let xref_at = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer<</Size {}/Root 1 0 R>>\nstartxref\n{xref_at}\n%%EOF",
            objects.len() + 1
        )
        .as_bytes(),
    );
    std::fs::write(path, out).unwrap();
}

/// Height of the page-number footer strip at the bottom of the window.
const FOOTER: u32 = 40;

/// Bounding box (width, height) of the pure-white pixels above the footer:
/// the blank page.
fn page_extent(img: &image::RgbaImage) -> (u32, u32) {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if y < img.height() - FOOTER && p.0 == [255, 255, 255, 255] {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x0 == u32::MAX {
        (0, 0)
    } else {
        (x1 - x0 + 1, y1 - y0 + 1)
    }
}

fn is_portrait(img: &image::RgbaImage) -> bool {
    let (w, h) = page_extent(img);
    w > 0 && h * 10 > w * 12
}

fn is_landscape(img: &image::RgbaImage) -> bool {
    let (w, h) = page_extent(img);
    h > 0 && w * 10 > h * 12
}

fn is_square(img: &image::RgbaImage) -> bool {
    let (w, h) = page_extent(img);
    w > 0 && w.abs_diff(h) * 20 < w
}

#[test]
fn fitted_page_uses_most_of_the_window_height() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fit.pdf");
    write_pdf(&file, &[(612, 792)]);
    let mut gui = Gui::open(&file);
    let img = gui.wait_for("the page to render", is_portrait);
    let (_, page_h) = page_extent(&img);
    assert!(
        page_h * 4 > img.height() * 3,
        "a letter page in fit mode must use most of the window height \
         (page {page_h}px of a {}px window)",
        img.height()
    );
}

#[test]
fn a_small_page_fills_the_window_too() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("small.pdf");
    // A receipt-sized page: a quarter of the window at one pixel per point.
    write_pdf(&file, &[(216, 288)]);
    let mut gui = Gui::open(&file);
    let before = gui.wait_for("the page to fill the window's height", |img| {
        let (_, h) = page_extent(img);
        h * 4 > img.height() * 3
    });
    let (before, _) = page_extent(&before);
    gui.resize_window(600, 560);
    // By its width: `page_extent` leaves out the page's last rows. The page
    // is 368 wide under a standard header bar, more under a compact one.
    let after = gui.wait_for("the page to follow the window", |img| {
        img.height() > 540 && page_extent(img).0 > 355
    });
    let (after, _) = page_extent(&after);
    assert!(after > before + 20, "the page grew: {before} to {after}");
}

#[test]
fn a_page_on_screen_outlives_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gone.pdf");
    write_pdf(&file, &[(216, 288)]);
    let mut gui = Gui::open(&file);
    gui.wait_for("the page to fill the window's height", |img| {
        let (_, h) = page_extent(img);
        h * 4 > img.height() * 3
    });
    std::fs::remove_file(&file).unwrap();
    gui.resize_window(600, 560);
    gui.wait_for("the window to resize", |img| img.height() > 540);
    // Long enough for the render the resize asked for to fail.
    std::thread::sleep(std::time::Duration::from_secs(1));
    let (w, h) = page_extent(&gui.capture());
    assert!(w > 330 && h > 450, "the page is still shown: {w}x{h}");
}

#[test]
fn period_and_comma_turn_pages_and_stop_at_the_ends() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pages.pdf");
    write_pdf(&file, &[(612, 792), (792, 612), (700, 700)]);
    let mut gui = Gui::open(&file);
    gui.wait_for("page 1 (portrait)", is_portrait);
    gui.key("comma");
    gui.wait_for("page 1 to stay put on `,`", is_portrait);
    gui.key("period");
    gui.wait_for("page 2 (landscape)", is_landscape);
    gui.key("period");
    gui.wait_for("page 3 (square)", is_square);
    gui.key("period");
    gui.wait_for("page 3 to stay put on `.`", is_square);
    gui.key("comma");
    gui.wait_for("page 2 again", is_landscape);
}

#[test]
fn zoom_grows_the_page_past_the_window_and_r_restores_fit() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("zoom.pdf");
    // The window takes the first page's shape and keeps it on a page turn,
    // so the portrait second page leaves room at the sides.
    write_pdf(&file, &[(792, 612), (612, 792)]);
    let mut gui = Gui::open(&file);
    gui.wait_for("page 1 (landscape)", is_landscape);
    gui.key("period");
    let fit = gui.wait_for("page 2 (portrait)", is_portrait);
    assert!(
        page_extent(&fit).0 + 60 < fit.width(),
        "a fitted portrait page leaves room at the sides"
    );
    gui.key("plus");
    gui.key("plus");
    gui.key("plus");
    // Grown past the window: the visible page spans the whole viewport.
    gui.wait_for("the zoomed page to fill the viewport", |img| {
        let (w, h) = page_extent(img);
        w + 40 > img.width() && h + FOOTER + 80 > img.height()
    });
    gui.key("r");
    gui.wait_for("`r` to restore the fit view", |img| {
        page_extent(img) == page_extent(&fit)
    });
}

#[test]
fn up_and_down_navigate_siblings_while_a_pdf_is_shown() {
    let dir = tempfile::tempdir().unwrap();
    write_pdf(&dir.path().join("a.pdf"), &[(612, 792), (792, 612)]);
    std::fs::write(dir.path().join("b.txt"), "sibling\n").unwrap();
    let mut gui = Gui::open(&dir.path().join("a.pdf"));
    gui.wait_for("the page to render", is_portrait);
    gui.key("Down");
    assert_eq!(gui.title(), "b.txt");
    gui.key("Up");
    assert_eq!(gui.title(), "a.pdf");
}
