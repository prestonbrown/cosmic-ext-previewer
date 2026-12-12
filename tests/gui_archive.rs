// SPDX-License-Identifier: GPL-3.0-only

//! Archive listing layout, driven on a private Xvfb display (see
//! `common::Gui`).

mod common;

use common::{Gui, diff_fraction};
use std::path::{Path, PathBuf};

/// A tar with fixed dates and sizes holding `names`, each with the same
/// five bytes of content.
fn tar_with(dir: &Path, file: &str, names: &[&str]) -> PathBuf {
    let path = dir.join(file);
    let mut b = tar::Builder::new(std::fs::File::create(&path).unwrap());
    for name in names {
        let mut h = tar::Header::new_gnu();
        h.set_size(5);
        h.set_mtime(1_700_000_000);
        h.set_mode(0o644);
        b.append_data(&mut h, name, &b"hello"[..]).unwrap();
    }
    b.finish().unwrap();
    path
}

#[test]
fn a_long_entry_name_takes_one_line_instead_of_wrapping() {
    let dir = tempfile::tempdir().unwrap();
    let long = format!("res/{}.service", "io.github.prestonbrown.cosmic-ext-previewer".repeat(6));
    let wrapped = tar_with(dir.path(), "long.tar", &[&long, "b.txt"]);
    let plain = tar_with(dir.path(), "short.tar", &["a.txt", "b.txt"]);

    let long_shot = Gui::open(&wrapped).capture();
    let short_shot = Gui::open(&plain).capture();

    // Below the two rows both listings are empty background; a wrapped
    // first entry would push the second row down into this band.
    let band = |img: &image::RgbaImage| {
        image::imageops::crop_imm(img, 0, 200, img.width(), img.height() - 200).to_image()
    };
    let diff = diff_fraction(&band(&long_shot), &band(&short_shot));
    assert!(
        diff < 0.001,
        "the long name must stay on one line ({:.2}% of the lower band differs)",
        diff * 100.0
    );
}
