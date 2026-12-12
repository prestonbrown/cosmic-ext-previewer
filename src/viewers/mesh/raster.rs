// SPDX-License-Identifier: GPL-3.0-only
// Rasterizer ported from cosmic-files src/stl.rs (GPL-3.0-only, same project
// family): fill_triangle and the lambert shading block of render_stl, driven
// by the orbit Camera.

use super::camera::Camera;
use super::normals::{PackedNormal, unpack};
use super::parse::Mesh;

/// Opaque background (previewer dark chrome).
pub const BG: [u8; 4] = [36, 38, 44, 255];
/// Wireframe edge color.
const WIRE: [u8; 4] = [220, 220, 230, 255];
/// Wireframe edges are approximate bands: pixels inside the triangle whose
/// smallest barycentric coordinate is within this fraction of an edge.
const EDGE_TOL: f32 = 0.03;

/// Pixel tests one frame may always spend, counted as the sum of the
/// triangles' screen bounding boxes: about 35 ms of rasterizing.
const PIXEL_WORK_FLOOR: f64 = 2e7;
/// Pixel tests per viewport pixel a frame may spend. Real parts measure 10
/// to 45 (bounding boxes overlap and overshoot thin triangles), so they keep
/// full resolution at any window size.
const PIXEL_WORK_PER_PIXEL: f64 = 64.0;
/// Shortest side a frame is shrunk to when it is over budget.
const MIN_BUDGET_SIDE: f32 = 32.0;

/// Pixel tests rasterizing `mesh` through `camera` at `viewport` would cost:
/// each drawable triangle's clipped screen bounding box.
pub fn pixel_work(mesh: &Mesh, camera: &Camera, viewport: (f32, f32)) -> f64 {
    let (w, h) = viewport;
    let projected: Vec<_> = mesh
        .tris
        .iter()
        .flatten()
        .map(|&v| camera.project(v, viewport))
        .collect();
    projected
        .chunks_exact(3)
        .filter_map(|t| {
            let [Some(a), Some(b), Some(c)] = [t[0], t[1], t[2]] else {
                return None;
            };
            let span = |lo: f32, hi: f32, max: f32| (hi.min(max) - lo.max(0.0)).max(0.0) + 1.0;
            let x = span(a.0.min(b.0).min(c.0), a.0.max(b.0).max(c.0), w);
            let y = span(a.1.min(b.1).min(c.1), a.1.max(b.1).max(c.1), h);
            Some(f64::from(x) * f64::from(y))
        })
        .sum()
}

/// `viewport`, shrunk with its shape kept until drawing `mesh` costs at most
/// the frame's pixel-work budget; unchanged when it already does.
pub fn affordable_viewport(mesh: &Mesh, camera: &Camera, viewport: (f32, f32)) -> (f32, f32) {
    let work = pixel_work(mesh, camera, viewport);
    let area = f64::from(viewport.0.max(1.0)) * f64::from(viewport.1.max(1.0));
    let budget = PIXEL_WORK_FLOOR.max(PIXEL_WORK_PER_PIXEL * area);
    if work <= budget {
        return viewport;
    }
    let short = viewport.0.min(viewport.1).max(1.0);
    let scale = ((budget / work).sqrt() as f32)
        .max(MIN_BUDGET_SIDE / short)
        .min(1.0);
    (
        (viewport.0 * scale).round().max(1.0),
        (viewport.1 * scale).round().max(1.0),
    )
}

/// Software-rasterize `mesh` through `camera` into an RGBA8 buffer,
/// flat-shaded: `render_shaded` without shading normals.
pub fn render_mesh(
    mesh: &Mesh,
    camera: &Camera,
    viewport: (f32, f32),
    wireframe: bool,
) -> (u32, u32, Vec<u8>) {
    render_shaded(mesh, None, camera, viewport, wireframe).frame
}

/// A rasterized frame and what it cost.
pub struct Rendered {
    /// Width, height and RGBA8 pixels.
    pub frame: (u32, u32, Vec<u8>),
    /// Time spent projecting the vertices and sizing the frame, which does
    /// not grow with the frame's area.
    pub setup: std::time::Duration,
    /// Time spent drawing the triangles, which grows with the frame's area
    /// (at most in proportion: small triangles cost the same at any size).
    pub fill: std::time::Duration,
}

/// Software-rasterize `mesh` through `camera` into an RGBA8 buffer.
///
/// `mesh` MUST already be normalized by the caller — call `mesh.normalized()`
/// once at load and render that; this function does not normalize.
///
/// Faces are depth-buffered per pixel and shaded with a two-sided lambert
/// term against a fixed light: per face, or with `normals` (three per
/// triangle, `normals::smooth_normals`) per corner and blended across the
/// face. Triangles with any
/// vertex behind the camera's near plane are skipped (no near-clipping —
/// acceptable for orbit previews at dist >= 1.5 on normalized meshes).
/// `wireframe` draws approximate edge bands (`EDGE_TOL`) in `WIRE` instead of
/// shaded fills.
///
/// A frame over its pixel-work budget (`affordable_viewport`) is drawn smaller than `viewport`, with
/// the same shape; the returned size says how big.
///
/// Panic-free for hostile meshes: NaN/inf vertices survive projection as
/// NaN/extreme screen coordinates, which `fill_triangle`'s clamp-before-cast
/// bounds and NaN barycentric comparisons reduce to zero or bounded writes.
pub fn render_shaded(
    mesh: &Mesh,
    normals: Option<&[[PackedNormal; 3]]>,
    camera: &Camera,
    viewport: (f32, f32),
    wireframe: bool,
) -> Rendered {
    let start = std::time::Instant::now();
    let viewport = affordable_viewport(mesh, camera, viewport);
    let (w, h) = (viewport.0.max(1.0) as u32, viewport.1.max(1.0) as u32);
    let mut buffer = vec![0u8; w as usize * h as usize * 4];
    for px in buffer.chunks_exact_mut(4) {
        px.copy_from_slice(&BG);
    }

    // 1. project all vertices once
    let projected: Vec<Option<(f32, f32, f32)>> = mesh
        .tris
        .iter()
        .flatten()
        .map(|&v| camera.project(v, (w as f32, h as f32)))
        .collect();

    let light = normalize([-0.4, -0.6, -0.7]);
    let lambert = |n: [f32; 3]| n[0] * light[0] + n[1] * light[1] + n[2] * light[2];
    // Inverse camera distance per pixel: perspective makes it linear in
    // screen space, and larger means nearer. 0.0 is "nothing drawn yet".
    let mut depth = vec![0.0f32; w as usize * h as usize];
    let setup = start.elapsed();
    for (i, v) in mesh.tris.iter().enumerate() {
        let base = i * 3;
        // Triangles with any vertex behind the near plane are skipped.
        let (Some(a), Some(b), Some(c)) =
            (&projected[base], &projected[base + 1], &projected[base + 2])
        else {
            continue;
        };
        let paint = if wireframe {
            Paint::Flat(WIRE)
        } else {
            // model-space normal keeps shading stable under camera orbits
            let face = lambert(normalize(cross(sub(v[1], v[0]), sub(v[2], v[0]))));
            match normals.and_then(|n| n.get(i)) {
                // Two-sided: each corner's normal is turned to the face's
                // side of the light, then lit, so the blend never crosses
                // from one side to the other inside a face.
                Some(corners) => Paint::Shaded(corners.map(|n| {
                    let lit = lambert(unpack(n));
                    if face < 0.0 { -lit } else { lit }.max(0.0)
                })),
                // two-sided lambert so closed and open meshes both shade sensibly
                None => Paint::Flat(gray(face.abs())),
            }
        };
        fill_triangle(
            &mut buffer,
            &mut depth,
            w as usize,
            h as usize,
            [(a.0, a.1), (b.0, b.1), (c.0, c.1)],
            [-a.2, -b.2, -c.2],
            paint,
            wireframe,
        );
    }
    Rendered {
        frame: (w, h, buffer),
        setup,
        fill: start.elapsed().saturating_sub(setup),
    }
}

/// How `fill_triangle` colors a triangle's pixels.
#[derive(Clone, Copy)]
enum Paint {
    Flat([u8; 4]),
    /// Lambert intensity (0..=1) at each corner, blended across the face.
    Shaded([f32; 3]),
}

/// The mesh's gray at lambert `intensity` (0..=1).
fn gray(intensity: f32) -> [u8; 4] {
    let shade = (0.30 + 0.70 * intensity) * 150.0;
    [shade as u8, shade as u8, (shade + 8.0) as u8, 255]
}

/// `src` (`from` pixels, RGBA8) averaged down to `to` pixels: each output
/// pixel is the mean of the source pixels whose centers fall inside it.
/// `from` is at least `to` on both axes.
pub fn downsample(src: &[u8], from: (u32, u32), to: (u32, u32)) -> Vec<u8> {
    let (fw, fh) = (from.0 as usize, from.1 as usize);
    let (tw, th) = (to.0.max(1) as usize, to.1.max(1) as usize);
    let span =
        |i: usize, f: usize, t: usize| (i * f / t, ((i + 1) * f / t).max(i * f / t + 1).min(f));
    let mut out = vec![0u8; tw * th * 4];
    for y in 0..th {
        let (y0, y1) = span(y, fh, th);
        for x in 0..tw {
            let (x0, x1) = span(x, fw, tw);
            let mut sum = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = &src[(sy * fw + sx) * 4..(sy * fw + sx) * 4 + 4];
                    for k in 0..4 {
                        sum[k] += u32::from(p[k]);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let at = (y * tw + x) * 4;
            for k in 0..4 {
                out[at + k] = ((sum[k] + n / 2) / n) as u8;
            }
        }
    }
    out
}

/// Scan-converts one pre-projected triangle (clamp-before-cast mins and
/// saturating-cast maxes keep hostile coordinates in bounds). Solid mode
/// fills pixels with all barycentric coords >= 0 and keeps the nearest
/// fragment per pixel via `depth` (inverse camera distance); `dist` is each
/// vertex's camera distance. Wireframe additionally requires one coord
/// within EDGE_TOL of an edge (approximate edge bands, not 1px lines) and
/// skips the depth test so every edge shows through.
#[allow(clippy::too_many_arguments)]
fn fill_triangle(
    buffer: &mut [u8],
    depth: &mut [f32],
    w: usize,
    h: usize,
    tri: [(f32, f32); 3],
    dist: [f32; 3],
    paint: Paint,
    wireframe: bool,
) {
    let (p0, p1, p2) = (tri[0], tri[1], tri[2]);
    let min_x = p0.0.min(p1.0).min(p2.0).floor().max(0.0) as usize;
    let max_x = (p0.0.max(p1.0).max(p2.0).ceil() as usize).min(w.saturating_sub(1));
    let min_y = p0.1.min(p1.1).min(p2.1).floor().max(0.0) as usize;
    let max_y = (p0.1.max(p1.1).max(p2.1).ceil() as usize).min(h.saturating_sub(1));
    let area = (p1.0 - p0.0) * (p2.1 - p0.1) - (p2.0 - p0.0) * (p1.1 - p0.1);
    if area.abs() < 1e-9 {
        return;
    }
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let w0 = ((p1.0 - px) * (p2.1 - py) - (p2.0 - px) * (p1.1 - py)) / area;
            let w1 = ((p2.0 - px) * (p0.1 - py) - (p0.0 - px) * (p2.1 - py)) / area;
            let w2 = 1.0 - w0 - w1;
            let inside = w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0;
            if inside && (!wireframe || w0 <= EDGE_TOL || w1 <= EDGE_TOL || w2 <= EDGE_TOL) {
                let near = w0 / dist[0] + w1 / dist[1] + w2 / dist[2];
                let at = y * w + x;
                if wireframe || near > depth[at] {
                    depth[at] = near;
                    let color = match paint {
                        Paint::Flat(c) => c,
                        Paint::Shaded(s) => gray(w0 * s[0] + w1 * s[1] + w2 * s[2]),
                    };
                    buffer[at * 4..at * 4 + 4].copy_from_slice(&color);
                }
            }
        }
    }
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len < 1e-9 {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / len, v[1] / len, v[2] / len]
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single_tri_mesh() -> Mesh {
        Mesh {
            tris: vec![[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]],
        }
        .normalized()
    }

    /// `n` triangles stacked along the view axis, each covering the whole
    /// starting view.
    fn stacked_window_sized(n: usize) -> (Mesh, Camera) {
        let tris = (0..n)
            .map(|i| {
                let z = i as f32 * 0.001;
                [[-100.0, -100.0, z], [100.0, -100.0, z], [0.0, 100.0, z]]
            })
            .collect();
        let norm = Mesh { tris }.normalized();
        let cam = super::super::fit_camera(&norm);
        (norm, cam)
    }

    #[test]
    fn heavy_overdraw_renders_within_the_frame_budget() {
        let (mesh, cam) = stacked_window_sized(20_000);
        let start = std::time::Instant::now();
        let (w, h, buf) = render_mesh(&mesh, &cam, (900.0, 700.0), false);
        let took = start.elapsed();
        // Loose enough for a loaded CI runner; drawing at full size takes
        // far longer, and the size check below catches that exactly.
        assert!(took < std::time::Duration::from_secs(3), "took {took:?}");
        // Smaller, with the window's shape, so the view scales it back up.
        assert!(w < 900 && h < 700, "{w}x{h}");
        assert!(
            ((w as f32 / h as f32) - 900.0 / 700.0).abs() < 0.05,
            "{w}x{h}"
        );
        assert!(buf.chunks_exact(4).any(|p| p != BG), "nothing drawn");
    }

    #[test]
    fn ordinary_meshes_render_at_full_size() {
        let cam = Camera::default();
        let (w, h, _) = render_mesh(&single_tri_mesh(), &cam, (900.0, 700.0), false);
        assert_eq!((w, h), (900, 700));
        // Overdraw like a real part's, at a small window and a 1440p one.
        let (mesh, cam) = stacked_window_sized(50);
        for vp in [(900.0, 700.0), (2560.0, 1440.0)] {
            assert_eq!(affordable_viewport(&mesh, &cam, vp), vp);
        }
    }

    #[test]
    fn renders_opaque_pixels_inside_triangle() {
        let cam = Camera::default();
        let (w, h, buf) = render_mesh(&single_tri_mesh(), &cam, (200.0, 200.0), false);
        assert_eq!((w, h), (200, 200));
        let lit = buf
            .chunks_exact(4)
            .filter(|p| p[3] == 255 && *p != BG)
            .count();
        assert!(lit > 50, "covered {lit} px");
    }

    /// Two triangles with the same screen footprint whose depths cross: A
    /// is near on the left and far on the right, B the opposite. Any
    /// whole-triangle ordering gets one half wrong.
    #[test]
    fn crossing_depths_resolve_per_pixel() {
        let (w, h) = (40usize, 40usize);
        let foot = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0)];
        let (red, blue) = ([255u8, 0, 0, 255], [0u8, 0, 255, 255]);
        let mut depth = vec![0.0f32; w * h];
        let mut buf = vec![0u8; w * h * 4];
        // depth is camera distance: smaller = nearer
        fill_triangle(
            &mut buf,
            &mut depth,
            w,
            h,
            foot,
            [1.0, 9.0, 1.0],
            Paint::Flat(red),
            false,
        );
        fill_triangle(
            &mut buf,
            &mut depth,
            w,
            h,
            foot,
            [9.0, 1.0, 9.0],
            Paint::Flat(blue),
            false,
        );
        let at = |x: usize, y: usize| buf[(y * w + x) * 4..(y * w + x) * 4 + 4].to_vec();
        // x=2,y=2: A depth ~1.5, B ~8.5 -> A (red). x=30,y=2: A ~7, B ~3 -> B (blue).
        assert_eq!(at(2, 2), red);
        assert_eq!(at(30, 2), blue);
    }

    #[test]
    fn draw_order_does_not_change_the_image() {
        let cam = Camera::default();
        let near = [[-0.6, -0.6, 0.4], [0.6, -0.6, 0.4], [0.0, 0.6, 0.4]];
        let far = [[-0.9, -0.5, -0.4], [0.9, -0.7, -0.5], [0.0, 0.9, -0.3]];
        let a = Mesh {
            tris: vec![near, far],
        };
        let b = Mesh {
            tris: vec![far, near],
        };
        let ra = render_mesh(&a, &cam, (120.0, 120.0), false).2;
        let rb = render_mesh(&b, &cam, (120.0, 120.0), false).2;
        assert!(ra == rb, "image depends on triangle order");
    }

    #[test]
    fn smooth_normals_blend_shades_across_a_curved_surface() {
        // A shallow fold seen from the front: flat, each face is one shade.
        let (s, c) = 20f32.to_radians().sin_cos();
        let mesh = Mesh {
            tris: vec![
                [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]],
                [[0.0, 1.0, 0.0], [0.0, 0.0, 0.0], [c, 0.0, s]],
            ],
        }
        .normalized();
        let cam = Camera::default();
        let shades = |normals: Option<&[[PackedNormal; 3]]>| {
            let r = render_shaded(&mesh, normals, &cam, (200.0, 200.0), false);
            r.frame
                .2
                .chunks_exact(4)
                .filter(|p| *p != BG)
                .map(|p| [p[0], p[1], p[2]])
                .collect::<std::collections::HashSet<_>>()
                .len()
        };
        assert_eq!(shades(None), 2);
        let normals = super::super::normals::smooth_normals(&mesh, 35.0);
        assert!(
            shades(Some(&normals)) > 4,
            "{} shades",
            shades(Some(&normals))
        );
    }

    #[test]
    fn downsample_averages_each_block() {
        // 4x2 black and white columns averaged to 2x1: each output pixel
        // covers one black and one white column.
        let (b, w) = ([0u8, 0, 0, 255], [255u8, 255, 255, 255]);
        let src: Vec<u8> = [b, w, b, w, b, w, b, w].concat();
        assert_eq!(
            downsample(&src, (4, 2), (2, 1)),
            [[128u8, 128, 128, 255]; 2].concat()
        );
        // A size that does not divide evenly still covers every output pixel.
        let src = vec![200u8; 5 * 5 * 4];
        assert_eq!(downsample(&src, (5, 5), (3, 3)), vec![200u8; 3 * 3 * 4]);
    }

    #[test]
    fn wireframe_draws_far_fewer_pixels() {
        let cam = Camera::default();
        let (_, _, solid) = render_mesh(&single_tri_mesh(), &cam, (200.0, 200.0), false);
        let (_, _, wire) = render_mesh(&single_tri_mesh(), &cam, (200.0, 200.0), true);
        let count = |b: &[u8]| b.chunks_exact(4).filter(|p| *p != BG).count();
        assert!(
            count(&wire) < count(&solid) / 4,
            "wire {} vs solid {}",
            count(&wire),
            count(&solid)
        );
    }

    #[test]
    fn wireframe_shows_hidden_edges_through_nearer_ones() {
        let (w, h) = (40usize, 40usize);
        let (red, blue) = ([255u8, 0, 0, 255], [0u8, 0, 255, 255]);
        let near = ([(0.0, 0.0), (40.0, 0.0), (0.0, 40.0)], [1.0; 3], red);
        let far = ([(0.0, 20.0), (40.0, 20.0), (20.0, 40.0)], [9.0; 3], blue);
        /// Screen footprint, per-vertex camera distance, colour.
        type Flat = ([(f32, f32); 3], [f32; 3], [u8; 4]);
        let draw = |tris: &[Flat]| {
            let mut depth = vec![0.0f32; w * h];
            let mut buf = vec![0u8; w * h * 4];
            for &(foot, dist, color) in tris {
                fill_triangle(
                    &mut buf,
                    &mut depth,
                    w,
                    h,
                    foot,
                    dist,
                    Paint::Flat(color),
                    true,
                );
            }
            buf
        };
        let (alone_near, alone_far, both) = (draw(&[near]), draw(&[far]), draw(&[near, far]));
        let px = |b: &[u8], i: usize| b[i * 4..i * 4 + 4].to_vec();
        // Pixels on an edge of both triangles: the far edge, drawn last,
        // must show there although the near triangle is in front.
        let crossings: Vec<usize> = (0..w * h)
            .filter(|&i| px(&alone_near, i) == red && px(&alone_far, i) == blue)
            .collect();
        assert!(!crossings.is_empty(), "the edges never cross");
        for i in crossings {
            assert_eq!(px(&both, i), blue, "hidden edge covered at {i}");
        }
    }

    #[test]
    fn degenerate_empty_mesh_renders_background_only() {
        let cam = Camera::default();
        let mesh = Mesh { tris: vec![] };
        let (w, h, buf) = render_mesh(&mesh, &cam, (64.0, 64.0), false);
        assert!(buf.chunks_exact(4).all(|p| *p == BG));
        let _ = (w, h);
    }

    /// Hostile coordinates survive parse (upstream semantics) and must walk
    /// through projection and fill_triangle without panicking; under the
    /// default camera these degenerate to no writes, leaving a pure
    /// background frame in both modes.
    #[test]
    fn nan_and_extreme_meshes_render_without_panic() {
        let mesh = Mesh {
            tris: vec![
                [[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                [
                    [f32::INFINITY, -f32::INFINITY, 0.0],
                    [3e38, -3e38, 3e38],
                    [-3e38, 3e38, -3e38],
                ],
                [[f32::NAN, f32::NAN, f32::NAN]; 3],
                [[-1e30, 0.0, 0.0], [1e30, 0.0, 0.0], [0.0, 1e30, 1e30]],
            ],
        };
        let cam = Camera::default();
        for wireframe in [false, true] {
            let (w, h, buf) = render_mesh(&mesh, &cam, (64.0, 64.0), wireframe);
            assert_eq!((w, h), (64, 64));
            assert_eq!(buf.len(), 64 * 64 * 4);
            assert!(
                buf.chunks_exact(4).all(|p| *p == BG),
                "hostile tris must not write pixels"
            );
        }
    }
}
