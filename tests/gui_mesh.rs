// SPDX-License-Identifier: GPL-3.0-only

//! Interactive STL viewer, driven on a private Xvfb display (see
//! `common::Gui`).

mod common;

use common::{Gui, diff_fraction};
use std::path::Path;

/// A binary STL tetrahedron with three differently-facing sides.
fn write_tetrahedron(path: &Path) {
    let tris: [[[f32; 3]; 3]; 4] = [
        [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    ];
    let mut bytes = vec![0u8; 80];
    bytes.extend_from_slice(&(tris.len() as u32).to_le_bytes());
    for tri in tris {
        bytes.extend_from_slice(&[0u8; 12]);
        for v in tri {
            for c in v {
                bytes.extend_from_slice(&c.to_le_bytes());
            }
        }
        bytes.extend_from_slice(&[0u8; 2]);
    }
    std::fs::write(path, bytes).unwrap();
}

fn open_tetrahedron(name: &str) -> (tempfile::TempDir, Gui) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(name);
    write_tetrahedron(&file);
    let gui = Gui::open(&file);
    (dir, gui)
}

/// Pixels that differ from the most common colour (the background).
fn foreground_pixels(img: &image::RgbaImage) -> usize {
    let mut counts = std::collections::HashMap::new();
    for p in img.pixels() {
        *counts.entry(p.0).or_insert(0usize) += 1;
    }
    let background = counts.iter().max_by_key(|(_, n)| **n).unwrap().0;
    img.pixels().filter(|p| &p.0 != background).count()
}

#[test]
fn horizontal_drag_rotates_the_mesh() {
    let (_dir, mut gui) = open_tetrahedron("drag-h.stl");
    let before = gui.capture();
    gui.drag(240, 300, 6, 0, 20);
    let after = gui.capture();
    assert!(
        diff_fraction(&before, &after) > 0.005,
        "a perfectly horizontal drag must rotate the mesh"
    );
}

#[test]
fn vertical_drag_rotates_the_mesh() {
    let (_dir, mut gui) = open_tetrahedron("drag-v.stl");
    let before = gui.capture();
    gui.drag(240, 300, 0, 5, 20);
    let after = gui.capture();
    assert!(
        diff_fraction(&before, &after) > 0.005,
        "a perfectly vertical drag must rotate the mesh"
    );
}

#[test]
fn diagonal_drag_out_and_back_returns_to_the_start_view() {
    let (_dir, mut gui) = open_tetrahedron("drag-back.stl");
    let before = gui.capture();
    gui.drag(240, 300, 4, 3, 15);
    let turned = gui.capture();
    assert!(diff_fraction(&before, &turned) > 0.005, "drag must rotate");
    // `r` is the documented way back to the default view.
    gui.key("r");
    assert!(
        diff_fraction(&before, &gui.capture()) < 0.001,
        "`r` must restore the default view"
    );
}

#[test]
fn w_toggles_wireframe_and_back() {
    let (_dir, mut gui) = open_tetrahedron("wire.stl");
    let shaded = gui.capture();
    gui.key("w");
    let wire = gui.capture();
    assert!(
        diff_fraction(&shaded, &wire) > 0.005,
        "`w` must switch to the wireframe rendering"
    );
    gui.key("w");
    assert!(diff_fraction(&shaded, &gui.capture()) < 0.001);
}

#[test]
fn wheel_up_zooms_in_and_wheel_down_zooms_out() {
    let (_dir, mut gui) = open_tetrahedron("wheel.stl");
    let start = foreground_pixels(&gui.capture());
    gui.wheel_up(240, 300, 3);
    let zoomed_in = foreground_pixels(&gui.capture());
    gui.wheel_down(240, 300, 6);
    let zoomed_out = foreground_pixels(&gui.capture());
    assert!(
        zoomed_in > start,
        "wheel up must enlarge ({start} -> {zoomed_in})"
    );
    assert!(
        zoomed_out < start,
        "wheel down must shrink ({start} -> {zoomed_out})"
    );
}

#[test]
fn plus_and_minus_keys_zoom_the_mesh() {
    let (_dir, mut gui) = open_tetrahedron("keys.stl");
    let start = foreground_pixels(&gui.capture());
    gui.key("plus");
    gui.key("equal");
    let zoomed_in = foreground_pixels(&gui.capture());
    gui.key("minus");
    gui.key("minus");
    gui.key("minus");
    let zoomed_out = foreground_pixels(&gui.capture());
    assert!(
        zoomed_in > start,
        "+ and = must enlarge ({start} -> {zoomed_in})"
    );
    assert!(
        zoomed_out < start,
        "- must shrink ({start} -> {zoomed_out})"
    );
}

#[test]
fn up_and_down_navigate_siblings_while_a_mesh_is_shown() {
    let dir = tempfile::tempdir().unwrap();
    write_tetrahedron(&dir.path().join("a.stl"));
    std::fs::write(dir.path().join("b.txt"), "sibling\n").unwrap();
    let mut gui = Gui::open(&dir.path().join("a.stl"));
    gui.key("Down");
    assert_eq!(gui.title(), "b.txt");
    gui.key("Up");
    assert_eq!(gui.title(), "a.stl");
}

#[test]
fn holding_a_drag_still_leaves_the_previewer_idle() {
    let (_dir, mut gui) = open_tetrahedron("held.stl");
    gui.press_and_move(240, 300, 30, 0);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let before = gui.cpu_time();
    std::thread::sleep(std::time::Duration::from_secs(1));
    let busy = gui.cpu_time() - before;
    gui.release();
    assert!(
        busy < std::time::Duration::from_millis(250),
        "used {busy:?} of CPU in 1 s with the button held and the pointer still"
    );
}
