// SPDX-License-Identifier: GPL-3.0-only

//! Font specimen viewer, driven on a private Xvfb display (see
//! `common::Gui`).

mod common;

use common::{Gui, diff_fraction};
use std::path::Path;

/// Copies a committed font fixture into `dir` under `name`, renaming its
/// family (same length, in the UTF-16BE and Mac Roman name records) so no
/// installed system font can stand in for it.
fn renamed_font(dir: &Path, fixture: &str, from: &str, to: &str, name: &str) -> std::path::PathBuf {
    assert_eq!(from.len(), to.len());
    let mut bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join(fixture),
    )
    .unwrap_or_else(|e| panic!("assets/{fixture} missing ({e}); see assets/README.md"));
    let utf16 = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<u8>>()
    };
    let mut replaced = 0;
    for (old, new) in [
        (utf16(from), utf16(to)),
        (from.as_bytes().to_vec(), to.as_bytes().to_vec()),
    ] {
        let mut i = 0;
        while i + old.len() <= bytes.len() {
            if bytes[i..i + old.len()] == old[..] {
                bytes[i..i + old.len()].copy_from_slice(&new);
                replaced += 1;
                i += old.len();
            } else {
                i += 1;
            }
        }
    }
    assert!(replaced > 0, "{fixture} has no {from:?} name record");
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// The rows below the heading: everything from 40% of the height down.
fn specimen_rows(img: &image::RgbaImage) -> image::RgbaImage {
    let top = img.height() * 2 / 5;
    image::imageops::crop_imm(img, 0, top, img.width(), img.height() - top).to_image()
}

#[test]
fn specimen_is_drawn_in_the_previewed_font() {
    let dir = tempfile::tempdir().unwrap();
    let sans = renamed_font(
        dir.path(),
        "test-font.ttf",
        "Liberation Sans",
        "Cpvtest Sans XY",
        "sans.ttf",
    );
    let mono = renamed_font(
        dir.path(),
        "test-font-mono.ttf",
        "Liberation Mono",
        "Cpvtest Mono XY",
        "mono.ttf",
    );

    let sans_rows = specimen_rows(&Gui::open(&sans).capture());
    let mono_rows = specimen_rows(&Gui::open(&mono).capture());

    assert!(
        diff_fraction(&sans_rows, &mono_rows) > 0.01,
        "a sans and a monospace font must not produce the same specimen"
    );
}

/// Rows of the capture that contain any pixel brighter than the dark
/// background: the specimen's ink.
fn ink_bands(img: &image::RgbaImage) -> Vec<(u32, u32)> {
    let inked =
        |y: u32| (0..img.width()).any(|x| img.get_pixel(x, y).0[..3].iter().all(|c| *c > 140));
    let mut bands = Vec::new();
    let mut start = None;
    // Skip the header bar at the top of the window.
    for y in 50..img.height() {
        match (inked(y), start) {
            (true, None) => start = Some(y),
            (false, Some(s)) => {
                bands.push((s, y));
                start = None;
            }
            _ => {}
        }
    }
    bands
}

#[test]
fn largest_specimen_row_is_not_clipped() {
    let dir = tempfile::tempdir().unwrap();
    let sans = renamed_font(
        dir.path(),
        "test-font.ttf",
        "Liberation Sans",
        "Cpvtest Clip XY",
        "clip.ttf",
    );
    let img = Gui::open(&sans).capture();
    let bands = ink_bands(&img);
    let (top, bottom) = *bands.last().expect("specimen ink");
    // The last row is 32 px text with brackets and parentheses, whose ink
    // spans close to the full em (about 30 px in Liberation Sans).
    assert!(
        bottom - top >= 26,
        "the 32 px row is cut short: {} px of ink (bands {bands:?})",
        bottom - top
    );
}
