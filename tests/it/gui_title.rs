// SPDX-License-Identifier: GPL-3.0-only

//! The header bar shows the file name, and follows it when the user steps
//! to another file (see `common::Gui`).

use crate::common::Gui;
use image::RgbaImage;

/// Height in pixels of the header bar strip.
const HEADER: u32 = 36;

fn header(img: &RgbaImage) -> RgbaImage {
    image::imageops::crop_imm(img, 0, 0, img.width(), HEADER).to_image()
}

/// Fraction of header pixels that differ between two captures.
fn header_diff(a: &RgbaImage, b: &RgbaImage) -> f64 {
    crate::common::diff_fraction(&header(a), &header(b))
}

fn same_text_two_names() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("alpha.txt"), dir.path().join("bravo-file.txt"));
    std::fs::write(&a, "same body\n").unwrap();
    std::fs::write(&b, "same body\n").unwrap();
    (dir, a, b)
}

#[test]
fn header_bar_draws_the_file_name() {
    let (_dir, a, b) = same_text_two_names();
    let first = Gui::open(&a).capture();
    let second = Gui::open(&b).capture();
    assert!(
        header_diff(&first, &second) > 0.01,
        "two files with the same body but different names must have different headers"
    );
}

#[test]
fn header_bar_follows_the_file_when_stepping_to_the_next_one() {
    let (_dir, a, b) = same_text_two_names();
    let fresh = Gui::open(&b).capture();
    let mut gui = Gui::open(&a);
    let before = gui.capture();
    gui.key("Down");
    assert_eq!(gui.title(), "bravo-file.txt");
    let stepped = gui.capture();
    assert!(
        header_diff(&before, &stepped) > 0.01,
        "the header must change when the file does"
    );
    assert!(
        header_diff(&fresh, &stepped) < 0.002,
        "after Down the header must show the new name, as if opened fresh"
    );
}
