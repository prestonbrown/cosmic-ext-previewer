// SPDX-License-Identifier: GPL-3.0-only

//! The window sizes itself to each file, read back from the X server on a
//! private Xvfb display (see `common::Gui`). Most tests use a 1920x1080
//! screen, where the cap (90%: 1728x972) leaves room for uncapped sizes.

use crate::common::{Gui, diff_fraction};
use std::path::{Path, PathBuf};

const HD: &str = "1920x1080";
/// The header bar's height: 39 at compact density, 47 at standard; the
/// tests run under whichever the desktop config says.
const HEADER: std::ops::RangeInclusive<u32> = 39..=47;

fn write_png(path: &Path, w: u32, h: u32) {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([(255 * x / w) as u8, (255 * y / h) as u8, 200, 255])
    });
    img.save(path).unwrap();
}

/// A one-page blank PDF of `w`x`h` points.
fn write_pdf(path: &Path, w: u32, h: u32) {
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 {w} {h}]>>"),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj{body}endobj\n", i + 1).as_bytes());
    }
    let xref_at = out.len();
    out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer<</Size 4/Root 1 0 R>>\nstartxref\n{xref_at}\n%%EOF").as_bytes(),
    );
    std::fs::write(path, out).unwrap();
}

/// A Rust file of `lines` short lines.
fn write_source(path: &Path, lines: usize) {
    let text: String = (0..lines)
        .map(|i| format!("fn f{i}() -> u32 {{ {i} }}\n"))
        .collect();
    std::fs::write(path, text).unwrap();
}

fn file(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    dir.path().join(name)
}

#[test]
fn a_wide_image_that_fits_opens_at_its_own_size() {
    let dir = tempfile::tempdir().unwrap();
    let wide = file(&dir, "wide.png");
    write_png(&wide, 1600, 400);
    let gui = Gui::open_on_screen(&wide, HD, &[]);
    let (w, h) = gui.wait_for_geometry("the window to fit the image", |(w, _)| w == 1600);
    assert!(
        HEADER.contains(&(h - 400)),
        "1600x400 plus the header bar, got {w}x{h}"
    );
}

#[test]
fn a_tall_image_is_held_to_the_screen_height_and_the_minimum_width() {
    let dir = tempfile::tempdir().unwrap();
    let tall = file(&dir, "tall.png");
    write_png(&tall, 300, 1200);
    let gui = Gui::open_on_screen(&tall, HD, &[]);
    // 90% of 1080 tall; the shrunk image (about 233 wide) gets the 360
    // minimum window width.
    gui.wait_for_geometry("the window to fit the image", |size| size == (360, 972));
}

#[test]
fn a_wide_image_too_big_for_the_screen_keeps_its_shape_without_bands() {
    let dir = tempfile::tempdir().unwrap();
    let wide = file(&dir, "wide.png");
    write_png(&wide, 1600, 400);
    // The default 800x600 screen: shrunk to the 720 cap width, 180 tall.
    let gui = Gui::open(&wide);
    let (w, h) = gui.wait_for_geometry("the window to fit the image", |(w, _)| w == 720);
    assert!(
        HEADER.contains(&(h - 180)),
        "720x180 plus the header bar, got {w}x{h}"
    );
}

#[test]
fn a_tiny_image_opens_the_minimum_window() {
    let dir = tempfile::tempdir().unwrap();
    let tiny = file(&dir, "tiny.png");
    write_png(&tiny, 16, 16);
    let gui = Gui::open_on_screen(&tiny, HD, &[]);
    gui.wait_for_geometry("the minimum window", |size| size == (360, 180));
}

#[test]
fn a_huge_image_is_scaled_into_the_cap_with_its_shape_kept() {
    let dir = tempfile::tempdir().unwrap();
    let huge = file(&dir, "huge.png");
    write_png(&huge, 4000, 3000);
    // The default 800x600 screen: the cap is 720x540.
    let gui = Gui::open(&huge);
    let (w, h) = gui.wait_for_geometry("the window to reach the cap", |(_, h)| h == 540);
    assert!(w <= 720, "{w}x{h} is wider than the cap");
    let shapes: Vec<f32> = HEADER.map(|hb| w as f32 / (h - hb) as f32).collect();
    assert!(
        shapes.iter().any(|s| (s - 4.0 / 3.0).abs() < 0.01),
        "the picture area keeps 4:3, got {w}x{h}"
    );
}

#[test]
fn a_pdf_opens_most_of_the_screen_tall_and_page_shaped() {
    let dir = tempfile::tempdir().unwrap();
    let pdf = file(&dir, "letter.pdf");
    write_pdf(&pdf, 612, 792);
    let gui = Gui::open_on_screen(&pdf, HD, &[]);
    // 85% of 1080; the page area under the header and above the footer is
    // letter-shaped (8.5:11).
    let (w, h) = gui.wait_for_geometry("the page-shaped window", |(w, h)| h == 918 && w < 800);
    assert!(
        (600..720).contains(&w),
        "letter width for a 918-tall window, got {w}x{h}"
    );
}

#[test]
fn a_long_source_file_is_a_hundred_columns_wide_and_three_quarters_tall() {
    let dir = tempfile::tempdir().unwrap();
    let long = file(&dir, "long.rs");
    write_source(&long, 400);
    let gui = Gui::open_on_screen(&long, HD, &[]);
    let (w, h) = gui.wait_for_geometry("the text window", |(_, h)| h == 810);
    // 100 columns of a 14 px monospace font (7.5 to 9 px each) plus padding.
    assert!((750..=950).contains(&w), "100 columns wide, got {w}x{h}");
}

#[test]
fn a_short_text_file_is_as_wide_but_only_as_tall_as_its_lines() {
    let dir = tempfile::tempdir().unwrap();
    let long = file(&dir, "long.rs");
    let short = file(&dir, "short.rs");
    write_source(&long, 400);
    write_source(&short, 3);
    let long_size = Gui::open_on_screen(&long, HD, &[])
        .wait_for_geometry("the long file's window", |(_, h)| h == 810);
    let gui = Gui::open_on_screen(&short, HD, &[]);
    let (w, h) = gui.wait_for_geometry("the short file's window", |(w, _)| w == long_size.0);
    assert_eq!(
        h, 240,
        "three lines get the minimum text height, got {w}x{h}"
    );
}

#[test]
fn down_from_a_wide_image_to_a_tall_one_changes_the_shape() {
    let dir = tempfile::tempdir().unwrap();
    write_png(&file(&dir, "a.png"), 1600, 400);
    write_png(&file(&dir, "b.png"), 300, 1200);
    let mut gui = Gui::open_on_screen(&file(&dir, "a.png"), HD, &[]);
    let (w, h) = gui.wait_for_geometry("the wide window", |(w, _)| w == 1600);
    assert!(w > h);
    gui.key("Down");
    gui.wait_for_geometry("the tall window", |size| size == (360, 972));
    gui.key("Up");
    gui.wait_for_geometry("the wide window again", |(w, _)| w == 1600);
}

#[test]
fn stepping_from_a_large_file_to_small_ones_shrinks_the_window_each_time() {
    let dir = tempfile::tempdir().unwrap();
    write_png(&file(&dir, "a.png"), 1600, 900);
    write_png(&file(&dir, "b.png"), 16, 16);
    write_source(&file(&dir, "c.rs"), 3);
    write_png(&file(&dir, "d.png"), 600, 400);
    let mut gui = Gui::open_on_screen(&file(&dir, "a.png"), HD, &[]);
    gui.wait_for_geometry("the large window", |(w, _)| w == 1600);
    gui.key("Down");
    gui.wait_for_geometry("the minimum window", |size| size == (360, 180));
    gui.key("Down");
    gui.wait_for_geometry("three lines of text", |(w, h)| h == 240 && w > 360);
    gui.key("Down");
    let (w, h) = gui.wait_for_geometry("the small image", |(w, _)| w == 600);
    assert!(
        HEADER.contains(&(h - 400)),
        "600x400 plus the header bar, got {w}x{h}"
    );
}

/// Whether two points are within a few pixels (odd sizes halve unevenly).
fn near(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() <= 2 && (a.1 - b.1).abs() <= 2
}

/// A file to step to: what it shows, and when the window fits it.
type Step = (&'static str, fn((u32, u32)) -> bool);

/// The center of the `HD` screen.
const SCREEN_CENTER: (i32, i32) = (960, 540);

#[test]
fn every_file_is_centered_on_the_screen_until_the_user_moves_the_window() {
    let dir = tempfile::tempdir().unwrap();
    write_png(&file(&dir, "a.png"), 1600, 400);
    write_png(&file(&dir, "b.png"), 300, 1200);
    write_png(&file(&dir, "c.png"), 16, 16);
    write_source(&file(&dir, "d.rs"), 3);
    write_png(&file(&dir, "e.png"), 800, 600);
    write_png(&file(&dir, "f.png"), 400, 200);
    let mut gui = Gui::open_on_screen(&file(&dir, "a.png"), HD, &[]);
    let steps: [Step; 5] = [
        ("the wide image", |(w, _)| w == 1600),
        ("the tall image", |size| size == (360, 972)),
        ("the minimum window", |size| size == (360, 180)),
        ("three lines of text", |(w, h)| h == 240 && w > 360),
        ("the 800x600 image", |(w, _)| w == 800),
    ];
    for (i, (what, ready)) in steps.into_iter().enumerate() {
        if i > 0 {
            gui.key("Down");
        }
        gui.wait_for_geometry(what, ready);
        gui.settle();
        let center = gui.center();
        assert!(
            near(center, SCREEN_CENTER),
            "{what} centered on {SCREEN_CENTER:?}, at {center:?}"
        );
    }
    // The user moves the window: the next file is centered on their spot.
    gui.move_window(200, 150);
    let spot = gui.center();
    gui.key("Down");
    gui.wait_for_geometry("the 400x200 image", |(w, _)| w == 400);
    gui.settle();
    assert!(
        near(gui.center(), spot),
        "centered on the user's {spot:?}, at {:?}",
        gui.center()
    );
}

#[test]
fn ctrl_plus_grows_the_window_about_its_center_and_later_files_follow() {
    let dir = tempfile::tempdir().unwrap();
    write_png(&file(&dir, "a.png"), 800, 400);
    write_png(&file(&dir, "b.png"), 400, 600);
    let mut gui = Gui::open_on_screen(&file(&dir, "a.png"), HD, &[]);
    let (w, h) = gui.wait_for_geometry("the image's own size", |(w, _)| w == 800);
    gui.settle();
    gui.key("ctrl+equal");
    let grown = gui.wait_for_geometry("a tenth larger", |(gw, _)| gw == 880);
    assert_eq!(grown.1, (h as f64 * 1.1).round() as u32, "from {w}x{h}");
    gui.settle();
    assert!(near(gui.center(), SCREEN_CENTER), "at {:?}", gui.center());
    // The next file opens a tenth larger than its own size too.
    gui.key("Down");
    // The image's height plus the same header.
    let own_h = 600 + (h - 400);
    gui.wait_for_geometry("the next file a tenth larger", |size| {
        size == (440, (own_h as f64 * 1.1).round() as u32)
    });
    gui.key("ctrl+0");
    gui.wait_for_geometry("the file's own size", |size| size == (400, own_h));
    // Ctrl+- with the image's zoom keys left alone: the window shrinks.
    gui.key("ctrl+minus");
    gui.wait_for_geometry("a tenth smaller", |size| {
        size == (364, (own_h as f64 / 1.1).round() as u32)
    });
}

#[test]
fn a_file_shown_right_after_ctrl_plus_is_fitted_once_the_app_goes_quiet() {
    let dir = tempfile::tempdir().unwrap();
    write_png(&file(&dir, "a.png"), 800, 400);
    write_png(&file(&dir, "b.png"), 400, 600);
    let mut gui = Gui::open_on_screen(&file(&dir, "a.png"), HD, &[]);
    let (_, h) = gui.wait_for_geometry("the image's own size", |(w, _)| w == 800);
    gui.settle();
    // Down well inside the quiet time that follows a user resize, and no
    // input after it.
    gui.keys_at_once(&["ctrl+equal", "Down"]);
    let own_h = 600 + (h - 400);
    gui.wait_for_geometry("the next file a tenth larger", |size| {
        size == (440, (own_h as f64 * 1.1).round() as u32)
    });
}

#[test]
fn a_window_near_the_screens_corner_grows_onto_the_screen() {
    let dir = tempfile::tempdir().unwrap();
    write_png(&file(&dir, "a.png"), 16, 16);
    write_png(&file(&dir, "b.png"), 1000, 600);
    let mut gui = Gui::open_on_screen(&file(&dir, "a.png"), HD, &[]);
    gui.wait_for_geometry("the minimum window", |size| size == (360, 180));
    gui.move_window(1500, 850);
    gui.key("Down");
    let (w, h) = gui.wait_for_geometry("the larger image", |(w, _)| w == 1000);
    gui.settle();
    let (x, y) = gui.position();
    assert_eq!(
        (x + w as i32, y + h as i32),
        (1920, 1080),
        "pushed against the bottom-right corner, at {x},{y} {w}x{h}"
    );
}

#[test]
fn a_user_resize_stands_and_the_next_file_opens_at_the_users_scale() {
    let dir = tempfile::tempdir().unwrap();
    write_png(&file(&dir, "a.png"), 1600, 400);
    write_png(&file(&dir, "b.png"), 300, 1200);
    let trace = [("COSMIC_EXT_PREVIEWER_TRACE", Path::new("1"))];
    let mut gui = Gui::open_on_screen(&file(&dir, "a.png"), HD, &trace);
    let (_, fitted_h) = gui.wait_for_geometry("the wide window", |(w, _)| w == 1600);
    // Well after the app's own request (its answer time is 1 s), so the
    // app cannot take it for the compositor answering one.
    std::thread::sleep(std::time::Duration::from_millis(1200));
    gui.resize_window(900, 700);
    std::thread::sleep(std::time::Duration::from_millis(800));
    assert_eq!(gui.geometry(), (900, 700), "the user's size stands");
    let log = gui.log();
    assert!(
        log.contains("resized 900x700 (User"),
        "the resize is recorded as the user's:\n{log}"
    );
    // One factor for both axes, the geometric mean of the two ratios; the
    // tall file's own window is 360x972, and 360 is the narrowest window.
    let scale = ((900.0 / 1600.0) * (700.0 / fitted_h as f64)).sqrt();
    let tall = (360, (972.0 * scale).round() as u32);
    assert!(scale < 0.95 && tall.1 < 972, "{scale}");
    gui.key("Down");
    gui.wait_for_geometry("the next file at the user's scale", |size| size == tall);
}

#[test]
fn a_maximize_and_the_size_it_returns_to_never_become_the_users_scale() {
    let dir = tempfile::tempdir().unwrap();
    write_png(&file(&dir, "a.png"), 1600, 400);
    write_png(&file(&dir, "b.png"), 300, 1200);
    write_png(&file(&dir, "c.png"), 600, 400);
    let mut gui = Gui::open_on_screen(&file(&dir, "a.png"), HD, &[]);
    let wide = gui.wait_for_geometry("the wide window", |(w, _)| w == 1600);
    // Past the app's answer time, so each size is the window manager's.
    std::thread::sleep(std::time::Duration::from_millis(1200));
    // Each key waits out the app's quiet time after a user resize.
    let quiet = std::time::Duration::from_millis(600);
    gui.set_maximized(true, (1920, 1080));
    std::thread::sleep(quiet);
    gui.key("Down");
    std::thread::sleep(std::time::Duration::from_millis(1200));
    gui.set_maximized(false, wide);
    std::thread::sleep(quiet);
    gui.key("Down");
    let (w, h) = gui.wait_for_geometry("the small image", |(w, _)| w == 600);
    assert!(
        HEADER.contains(&(h - 400)),
        "600x400 plus the header bar at scale 1, got {w}x{h}"
    );
}

#[test]
fn going_back_before_the_window_answers_ends_at_the_first_files_size() {
    let dir = tempfile::tempdir().unwrap();
    write_png(&file(&dir, "a.png"), 1600, 400);
    write_png(&file(&dir, "b.png"), 300, 1200);
    let mut gui = Gui::open_on_screen(&file(&dir, "a.png"), HD, &[]);
    let a = gui.wait_for_geometry("the wide window", |(w, _)| w == 1600);
    gui.settle();
    let shown = gui.capture();
    // Down to the tall file and straight back, before its size lands.
    gui.keys_at_once(&["Down", "Up"]);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert_eq!(gui.geometry(), a, "the first file's window");
    gui.wait_for("the first file drawn as before", |img| {
        img.dimensions() == shown.dimensions() && diff_fraction(&shown, img) == 0.0
    });
}
