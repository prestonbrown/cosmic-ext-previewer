// SPDX-License-Identifier: GPL-3.0-only

//! Image viewer, driven on a private Xvfb display (see `common::Gui`).

use crate::common::{Gui, coverage, diff_fraction};
use std::path::Path;

/// A `w`×`h` PNG with a vertical colour gradient (no flat areas, so stale
/// pixels left behind by a redraw are visible against the background).
fn write_png(path: &Path, w: u32, h: u32) {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([(255 * x / w) as u8, (255 * y / h) as u8, 200, 255])
    });
    img.save(path).unwrap();
}

#[test]
fn zooming_in_then_back_to_fit_leaves_no_trace() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("trace.png");
    write_png(&file, 64, 48);
    let mut gui = Gui::open(&file);
    let fit = gui.capture();
    gui.key("plus");
    gui.key("plus");
    gui.key("plus");
    assert!(diff_fraction(&fit, &gui.capture()) > 0.001, "`+` must zoom");
    gui.key("minus");
    gui.key("f");
    let back = gui.capture();
    let stale = fit
        .pixels()
        .zip(back.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(stale, 0, "{stale} pixels differ from the original fit view");
}

#[test]
fn zoom_grows_the_image_past_the_window_and_f_refits() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("grow.png");
    // A 100x20 image opens the minimum window (360x180), where it sits
    // small in the middle.
    write_png(&file, 100, 20);
    let mut gui = Gui::open(&file);
    let fit = gui.capture();
    let background = *fit.get_pixel(5, fit.height() - 5);
    let covered = |img: &image::RgbaImage| coverage(img, background);
    assert!(covered(&fit) < 0.4, "a 100x20 image sits inside the window");
    for _ in 0..10 {
        gui.key("plus");
    }
    // 100x20 at 1.25^10 is about 930x186: it overflows the window both
    // ways and covers all of it (scrollbars included).
    // A key can land after `settle` saw two equal frames, so wait for the
    // result itself.
    gui.wait_for("the zoomed image to fill the window", |img| {
        covered(img) > 0.9
    });
    gui.key("f");
    gui.wait_for("`f` to refit", |img| diff_fraction(&fit, img) == 0.0);
}

#[test]
fn shift_equal_and_equal_both_zoom_in() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("equal.png");
    write_png(&file, 100, 80);
    let mut gui = Gui::open(&file);
    let fit = gui.capture();
    gui.key("equal");
    let once = gui.capture();
    assert!(diff_fraction(&fit, &once) > 0.001, "`=` must zoom in");
    gui.key("shift+equal");
    assert!(
        diff_fraction(&once, &gui.capture()) > 0.001,
        "`+` (Shift+`=`) must zoom in"
    );
}

/// Writes an animated GIF whose frames are solid red, green and blue.
fn write_rgb_gif(path: &Path, size: u32) {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, Rgba, RgbaImage};
    let mut encoder = GifEncoder::new(std::fs::File::create(path).unwrap());
    encoder.set_repeat(Repeat::Infinite).unwrap();
    for colour in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]] {
        let frame = RgbaImage::from_pixel(size, size, Rgba(colour));
        encoder
            .encode_frame(Frame::from_parts(
                frame,
                0,
                0,
                Delay::from_numer_denom_ms(200, 1),
            ))
            .unwrap();
    }
}

#[test]
fn animated_gif_cycles_its_frames() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rgb.gif");
    write_rgb_gif(&file, 120);
    let mut gui = Gui::open(&file);
    let mut seen = std::collections::HashSet::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while seen.len() < 3 && std::time::Instant::now() < deadline {
        let img = gui.capture();
        let centre = img.get_pixel(img.width() / 2, img.height() / 2).0;
        seen.insert(centre);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for colour in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]] {
        assert!(
            seen.contains(&colour),
            "frame {colour:?} never shown (saw {seen:?})"
        );
    }
}

#[test]
fn svg_zoom_rerenders_and_f_refits() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("zoom.svg");
    std::fs::write(
        &file,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200"><rect width="300" height="200" fill="#ffffff"/><circle cx="150" cy="100" r="60" fill="#c02020"/></svg>"##,
    )
    .unwrap();
    let mut gui = Gui::open(&file);
    // The drawing lands after the file is parsed off-thread, in the
    // stand-in window; the window then fits it, and the drawing fills most
    // of the window.
    let own_background = |img: &image::RgbaImage| *img.get_pixel(5, img.height() - 5);
    gui.wait_for("the window to fit the drawing", |img| {
        coverage(img, own_background(img)) > 0.5
    });
    // The resize asks for a re-render at the new size; let it land.
    gui.settle();
    let fit = gui.capture();
    let background = own_background(&fit);
    let covered = |img: &image::RgbaImage| coverage(img, background);
    for _ in 0..9 {
        gui.key("plus");
    }
    gui.wait_for("the zoomed drawing to fill the window", |img| {
        covered(img) > 0.9
    });
    gui.key("f");
    gui.wait_for("`f` to refit", |img| diff_fraction(&fit, img) == 0.0);
}
