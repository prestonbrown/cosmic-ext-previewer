// SPDX-License-Identifier: GPL-3.0-only

//! Text viewer behavior, driven on a private Xvfb display (see
//! `common::Gui`).

mod common;

use common::{Gui, diff_fraction};

fn numbered(word: &str) -> String {
    (1..=400).map(|i| format!("{word} {i}\n")).collect()
}

#[test]
fn navigating_to_a_text_file_starts_at_its_top() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), numbered("alpha")).unwrap();
    std::fs::write(dir.path().join("b.txt"), numbered("bravo")).unwrap();

    let fresh = Gui::open(&dir.path().join("b.txt")).capture();

    let mut gui = Gui::open(&dir.path().join("a.txt"));
    gui.wheel_down(20, 200, 8);
    gui.key("Down");
    assert_eq!(gui.title(), "b.txt");
    let navigated = gui.capture();

    let diff = diff_fraction(&fresh, &navigated);
    assert!(
        diff < 0.002,
        "b.txt reached by Down must look like b.txt opened fresh ({:.1}% of pixels differ)",
        diff * 100.0
    );
}

#[test]
fn wheel_scrolls_text_from_anywhere_in_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wheel.txt");
    std::fs::write(&file, numbered("line")).unwrap();

    let mut gui = Gui::open(&file);
    let before = gui.capture();
    // Far right of the window, well past the end of every short line.
    gui.wheel_down(before.width() - 40, before.height() / 2, 5);
    let after = gui.capture();

    assert!(
        diff_fraction(&before, &after) > 0.005,
        "wheel over the empty right side of the window must scroll the text"
    );
}
