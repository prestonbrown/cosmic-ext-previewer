// SPDX-License-Identifier: GPL-3.0-only

//! Markdown, CSV and archive views, driven on a private Xvfb display (see
//! `common::Gui`).

use crate::common::{Gui, diff_fraction};
use std::io::Write;

const MARKDOWN: &str = "# Heading\n\nSome **bold** text and a [link](https://example.invalid/).\n\n- one\n- two\n\n```\ncode block\n```\n";

#[test]
fn m_flips_markdown_between_rendered_and_source_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.md");
    std::fs::write(&file, MARKDOWN).unwrap();

    let mut gui = Gui::open(&file);
    let rendered = gui.capture();
    gui.key("m");
    gui.settle();
    let source = gui.capture();
    gui.key("m");
    gui.settle();
    let rendered_again = gui.capture();

    assert!(
        diff_fraction(&rendered, &source) > 0.01,
        "source view must look different from the rendering"
    );
    assert!(
        diff_fraction(&rendered, &rendered_again) < 0.002,
        "a second m must bring the rendering back"
    );
}

#[test]
fn m_does_nothing_for_a_file_that_is_not_markdown() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plain.txt");
    std::fs::write(&file, MARKDOWN).unwrap();

    let mut gui = Gui::open(&file);
    let before = gui.capture();
    gui.key("m");
    gui.settle();
    let after = gui.capture();
    assert!(diff_fraction(&before, &after) < 0.002);
}

#[test]
fn a_csv_is_laid_out_as_a_table_not_as_text() {
    let dir = tempfile::tempdir().unwrap();
    let csv = "name,qty,note\nwidget,3,first\ngadget,12,second\n";
    std::fs::write(dir.path().join("t.csv"), csv).unwrap();
    std::fs::write(dir.path().join("t.txt"), csv).unwrap();

    let table = Gui::open(&dir.path().join("t.csv")).capture();
    let text = Gui::open(&dir.path().join("t.txt")).capture();
    // Each window is sized to its content, so compare the area both share.
    let (w, h) = (
        table.width().min(text.width()),
        table.height().min(text.height()),
    );
    let shared = |img: &image::RgbaImage| image::imageops::crop_imm(img, 0, 0, w, h).to_image();
    assert!(
        diff_fraction(&shared(&table), &shared(&text)) > 0.005,
        "csv and the same bytes as .txt must not render alike"
    );
}

#[test]
fn an_archive_listing_draws_the_entry_names() {
    let dir = tempfile::tempdir().unwrap();
    let make = |name: &str, entry: &str| {
        let path = dir.path().join(name);
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        z.start_file(entry, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"data").unwrap();
        z.finish().unwrap();
        path
    };
    let a = make("a.zip", "alpha-entry.txt");
    let b = make("b.zip", "bravo-entry.txt");
    let shot_a = Gui::open(&a).capture();
    let shot_b = Gui::open(&b).capture();
    assert!(
        diff_fraction(&shot_a, &shot_b) > 0.0005,
        "different entry names must give different pictures"
    );
}

#[test]
fn a_small_table_fits_its_window_without_scrolling() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("beds.csv");
    std::fs::write(
        &file,
        "plot,crop,planted,notes\nnorth,beans,in the month of May,sow after the last frost\nsouth,squash,in June,needs compost\n",
    )
    .unwrap();
    let mut gui = Gui::open(&file);
    crate::common::assert_nothing_along_the_bottom(&gui.capture());
}
