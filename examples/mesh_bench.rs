// SPDX-License-Identifier: GPL-3.0-only
//! Load every mesh file given on the command line and print, per file, the
//! loader result, triangle count, default-view fit, pixel work and frame size
//! of the full frame, load time and frame render times: the resting frame
//! and the drag frames as the viewer draws them (`State::render`), the first
//! drag frame (which builds the simplified drag mesh) apart from the rest.
//!
//! Set MESH_PNG=<dir> to save each frame, MESH_VIEW=yaw,pitch,dist for a
//! different camera, MESH_SCALE=1.25 for the viewer's frames on a display
//! of that scale.
//!
//! usage: cargo run --release --example mesh_bench -- <files...>

use cosmic_ext_previewer::viewers::mesh::{Camera, State, loader, normals, parse, raster};
use std::path::Path;
use std::time::Instant;

fn main() {
    let scale: f32 = std::env::var("MESH_SCALE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1.0);
    for arg in std::env::args().skip(1) {
        let path = Path::new(&arg);
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let t = Instant::now();
        match loader::load(path) {
            Err(e) => println!("ERR\t{size}\t{:.0?}\t{e}\t{arg}", t.elapsed()),
            Ok(mesh) => {
                let load = t.elapsed();
                let norm = mesh.normalized();
                let home = cosmic_ext_previewer::viewers::mesh::fit_camera(&norm);
                let mut cam = home;
                // MESH_VIEW="yaw,pitch,dist" overrides the default view.
                if let Ok(v) = std::env::var("MESH_VIEW") {
                    let n: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                    if let [yaw, pitch, dist] = n[..] {
                        cam = Camera { yaw, pitch, dist, ..home };
                    }
                }
                // Fraction of the viewport's short side the default view's
                // projected bounding box spans, per axis (width, height).
                let (lo, hi) = parse::bounds(
                    norm.tris
                        .iter()
                        .flatten()
                        .filter_map(|v| cam.project(*v, (900.0, 700.0)).map(|(x, y, _)| [x, y])),
                );
                let fit = format!("fit {:.2}x{:.2} dist {:.2}", (hi[0] - lo[0]) / 700.0, (hi[1] - lo[1]) / 700.0, cam.dist);
                let work = raster::pixel_work(&norm, &cam, (900.0, 700.0)) / 1e6;
                let (w, h, rgba) = raster::render_mesh(&norm, &cam, (900.0, 700.0), false);
                // Pixels that change when the triangle order is reversed: z-fighting
                // between coincident faces shows up here, a correct depth test
                // gives zero.
                let flipped = cosmic_ext_previewer::viewers::mesh::Mesh {
                    tris: norm.tris.iter().rev().copied().collect(),
                };
                let (_, _, other) = raster::render_mesh(&flipped, &cam, (900.0, 700.0), false);
                let order_diff = rgba.chunks_exact(4).zip(other.chunks_exact(4)).filter(|(a, b)| a != b).count();
                // MESH_PNG=<dir> saves the full-size frame as <dir>/<name>.png.
                if let Ok(dir) = std::env::var("MESH_PNG") {
                    let name = path.file_stem().unwrap_or_default().to_string_lossy();
                    let _ = image::RgbaImage::from_raw(w, h, rgba)
                        .map(|im| im.save(Path::new(&dir).join(format!("{name}.png"))));
                }
                let t = Instant::now();
                let mut state = State::new(mesh.clone());
                let setup = t.elapsed();
                let t = Instant::now();
                let _ = normals::smooth_normals(&norm, normals::CREASE_DEG);
                let smooth = t.elapsed();
                state.camera = cam;
                let t = Instant::now();
                let _ = state.render((900.0, 700.0), scale);
                let full = t.elapsed();
                let first_samples = state.rest_samples().unwrap_or(0.0);
                state.set_dragging(true);
                let t = Instant::now();
                state.camera.rotate(3.0, 1.0);
                let _ = state.render((900.0, 700.0), scale);
                let first_drag = t.elapsed();
                let frames: Vec<_> = (0..30)
                    .map(|_| {
                        state.camera.rotate(3.0, 1.0);
                        let t = Instant::now();
                        let _ = state.render((900.0, 700.0), scale);
                        t.elapsed()
                    })
                    .collect();
                let drag = frames.iter().sum::<std::time::Duration>() / frames.len() as u32;
                let drag_max = frames.iter().max().copied().unwrap_or_default();
                // The frame drawn when the drag ends, with the first resting
                // frame's cost to go by.
                state.set_dragging(false);
                let t = Instant::now();
                let _ = state.render((900.0, 700.0), scale);
                let settle = t.elapsed();
                let settle_samples = state.rest_samples().unwrap_or(0.0);
                println!(
                    "OK\t{size}\t{load:.0?}\t{}\ttris\t{fit}\twork {work:.1}M px\tframe {w}x{h}\torder-diff {order_diff} px\tstate {setup:.0?} (normals {smooth:.0?})\trest {full:.0?} x{first_samples}\tsettle {settle:.0?} x{settle_samples}\tfirst-drag {first_drag:.0?}\tdrag {drag:.0?} max {drag_max:.0?}\t{arg}",
                    mesh.tris.len()
                );
            }
        }
    }
}
