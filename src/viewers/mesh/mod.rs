// SPDX-License-Identifier: GPL-3.0-only

pub mod camera;
pub mod gltf_loader;
pub mod loader;
pub mod obj_loader;
pub mod ply_loader;
pub mod polygon;
pub mod normals;
pub mod parse;
pub mod threemf_loader;
pub mod raster;
#[cfg(feature = "step-occt")]
pub mod step_loader;

use crate::registry::{Rank, Viewer};
use mime::Mime;
use std::path::Path;

pub use camera::Camera;
pub use loader::Loaded;
pub use parse::Mesh;

/// Mesh files above this size parse off the UI thread (see app::parse_async).
pub const PARSE_ASYNC_ABOVE: u64 = 4 * 1000 * 1000;
/// While dragging, the mesh is rasterized at reduced resolution: each
/// viewport dimension is scaled by this factor.
pub const LOD_SCALE: f32 = 0.4;
/// Floor for the scaled-down drag viewport, keeping tiny windows usable.
pub const LOD_MIN: f32 = 96.0;
/// Meshes above this many triangles drag with a simplified copy: raster
/// cost grows with triangle count, not pixels, so a reduced viewport alone
/// leaves a 1M-triangle part at a few frames per second.
pub const DRAG_SIMPLIFY_ABOVE: usize = 50_000;
/// Vertex-clustering grid for the drag copy, in cells per unit of the
/// normalized mesh (which spans about 2 units): one cell is about a pixel at
/// the reduced drag viewport.
const DRAG_GRID: f32 = 150.0;
/// Samples per pixel side a resting frame may be drawn with, best first;
/// the frame is drawn that much larger and averaged down, which smooths
/// its edges. 1.0 is the frame drawn as is.
const SUPERSAMPLE: [f32; 3] = [2.0, 1.5, 1.0];
/// Time a resting frame may take with supersampling: up to
/// `REST_BUDGET_RATIO` times the plain frame's, within these bounds. A frame
/// that costs more without it is drawn without it.
const REST_BUDGET_MIN: std::time::Duration = std::time::Duration::from_millis(150);
const REST_BUDGET_MAX: std::time::Duration = std::time::Duration::from_millis(400);
const REST_BUDGET_RATIO: u32 = 3;

pub struct MeshViewer;

impl Viewer for MeshViewer {
    fn id(&self) -> &'static str {
        "mesh"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        // File managers frequently sniff ASCII STL as text/plain; the
        // extension claim must win regardless of the passed mime.
        if loader::claimed_by(mime.essence_str(), path).is_some() {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

/// Share of the window's short side the model's longest projected side
/// fills in the starting view.
pub const FIT_FILL: f32 = 0.82;

/// The default view with its distance set so the model's projected bounding
/// box fills `FIT_FILL` of a square window, whatever its shape or format.
pub fn fit_camera(norm: &Mesh) -> Camera {
    let mut cam = Camera::default();
    // Look at the middle of the model's extent as seen in this view (the
    // bounding-box center is off-screen-center for a model that does not
    // fill its corners).
    let (lo, hi) = parse::bounds(norm.tris.iter().flatten().map(|v| cam.to_view_axes(*v)));
    if (0..3).all(|i| lo[i].is_finite() && hi[i].is_finite() && lo[i] <= hi[i]) {
        cam.target = cam.from_view_axes([
            (lo[0] + hi[0]) * 0.5,
            (lo[1] + hi[1]) * 0.5,
            (lo[2] + hi[2]) * 0.5,
        ]);
    }
    const SIDE: f32 = 1000.0;
    for _ in 0..6 {
        let (lo, hi) = parse::bounds(
            norm.tris
                .iter()
                .flatten()
                .filter_map(|v| cam.project(*v, (SIDE, SIDE)).map(|(x, y, _)| [x, y])),
        );
        let extent = ((hi[0] - lo[0]).max(hi[1] - lo[1])) / SIDE;
        if !extent.is_finite() || extent <= 0.0 {
            break;
        }
        // Perspective enlarges the near side, so the extent's middle drifts
        // off-center: nudge the target by the leftover offset (pixels to
        // view units at the target's distance).
        let units_per_px = cam.dist / (0.5 * SIDE * camera::FOCAL);
        let shift = cam.from_view_axes([
            ((lo[0] + hi[0]) * 0.5 - SIDE * 0.5) * units_per_px,
            -((lo[1] + hi[1]) * 0.5 - SIDE * 0.5) * units_per_px,
            0.0,
        ]);
        for (t, s) in cam.target.iter_mut().zip(shift) {
            *t += s;
        }
        // Screen size is close to inverse distance: converge in a few steps.
        // The floor keeps the camera outside the normalized sphere.
        cam.dist = (cam.dist * extent / FIT_FILL).clamp(MIN_FIT_DIST, camera::MAX_DIST);
    }
    cam
}

/// Closest the framing may bring the camera: beyond the normalized sphere.
const MIN_FIT_DIST: f32 = 2.2;

/// A load with the shading normals of its triangles: the part of building
/// a view that is worth doing off the UI thread (about 0.4 s for a
/// million-triangle part).
#[derive(Clone, Debug)]
pub struct Prepared {
    pub loaded: Loaded,
    normals: Vec<[normals::PackedNormal; 3]>,
}

impl Prepared {
    pub fn new(loaded: Loaded) -> Self {
        // Normalizing moves and scales uniformly, which leaves the normals
        // as they are: they can be taken from the mesh as loaded.
        let normals = normals::smooth_normals(&loaded.mesh, normals::CREASE_DEG);
        Self { loaded, normals }
    }
}

/// Interactive mesh view state: the loaded mesh, its normalized render copy,
/// the orbit camera, and the drag flag.
pub struct State {
    pub mesh: Mesh,
    pub norm: Mesh,
    pub camera: Camera,
    /// The framed starting view; `r` returns here.
    pub home: Camera,
    /// What the loader left out, shown beside the model.
    pub note: Option<String>,
    pub wireframe: bool,
    pub dragging: bool,
    /// The last rasterized frame and what it was drawn with. `view()` runs
    /// after every event, most of which leave the camera alone; re-drawing
    /// a large mesh each time starves the drag of frames.
    last_frame: std::cell::RefCell<Option<(FrameKey, cosmic::widget::image::Handle)>>,
    /// Simplified `norm` used while dragging, built on the first drag.
    drag_mesh: std::cell::OnceCell<Mesh>,
    /// Shading normals of `norm`, three per triangle.
    normals: Vec<[normals::PackedNormal; 3]>,
    /// What the last resting frame cost, to choose the next one's
    /// supersampling.
    rest_cost: std::cell::Cell<Option<FrameCost>>,
}

#[derive(Clone, Copy, PartialEq)]
struct FrameKey {
    camera: Camera,
    viewport: (f32, f32),
    wireframe: bool,
    /// Drag and resting frames of one size differ in mesh and sampling.
    dragging: bool,
}

/// A frame's measured cost (`raster::Rendered`) and its samples per pixel
/// side.
#[derive(Clone, Copy, Debug)]
struct FrameCost {
    setup: std::time::Duration,
    fill: std::time::Duration,
    samples: f32,
}

impl FrameCost {
    /// Expected time at `samples` per pixel side: fill grows with the
    /// area, which is an overestimate for meshes of tiny triangles.
    fn at(&self, samples: f32) -> std::time::Duration {
        let ratio = (samples / self.samples).powi(2);
        self.setup + self.fill.mul_f32(ratio)
    }
}

/// The most samples per pixel side whose expected time, after `spent`
/// already gone, keeps a resting frame within its budget (`REST_BUDGET_*`).
fn affordable_samples(cost: &FrameCost, spent: std::time::Duration) -> f32 {
    let budget = (cost.at(1.0) * REST_BUDGET_RATIO).clamp(REST_BUDGET_MIN, REST_BUDGET_MAX);
    SUPERSAMPLE
        .into_iter()
        .find(|&k| spent + cost.at(k) <= budget)
        .unwrap_or(1.0)
}

impl State {
    pub fn new(mesh: Mesh) -> Self {
        Self::from_prepared(Prepared::new(Loaded { mesh, note: None }))
    }

    /// The view of a load and its shading normals, the note included.
    pub fn from_prepared(prepared: Prepared) -> Self {
        let Prepared {
            loaded: Loaded { mesh, note },
            normals,
        } = prepared;
        let norm = mesh.normalized();
        let home = fit_camera(&norm);
        Self {
            mesh,
            norm,
            camera: home,
            home,
            note,
            wireframe: false,
            dragging: false,
            last_frame: std::cell::RefCell::new(None),
            drag_mesh: std::cell::OnceCell::new(),
            normals,
            rest_cost: std::cell::Cell::new(None),
        }
    }

    /// Samples per pixel side of the last resting frame; None before the
    /// first.
    pub fn rest_samples(&self) -> Option<f32> {
        self.rest_cost.get().map(|c| c.samples)
    }

    /// Back to the framed starting view.
    pub fn reset_view(&mut self) {
        self.camera = self.home;
    }

    /// Drag-state transition; tracks the gesture so `render` can drop to
    /// the reduced-resolution viewport.
    pub fn set_dragging(&mut self, dragging: bool) {
        self.dragging = dragging;
    }

    /// Rasterize through the current camera into an RGBA image handle for
    /// a view `logical` units in size on a display with `scale` pixels per
    /// unit. At rest the frame has the view's physical pixels, drawn with
    /// smooth shading and as much supersampling as its budget (`REST_BUDGET_*`) affords.
    /// While dragging, it is drawn at a reduced viewport
    /// (`LOD_SCALE`/`LOD_MIN` of the logical size), from the simplified
    /// mesh when the part is dense (`DRAG_SIMPLIFY_ABOVE`); the caller
    /// scales the handle to the view. An unchanged view reuses the last
    /// frame.
    pub fn render(&self, logical: (f32, f32), scale: f32) -> cosmic::widget::image::Handle {
        let vp = if self.dragging {
            (
                (logical.0 * LOD_SCALE).max(LOD_MIN),
                (logical.1 * LOD_SCALE).max(LOD_MIN),
            )
        } else {
            physical_size(logical, scale)
        };
        let key = FrameKey {
            camera: self.camera,
            viewport: vp,
            wireframe: self.wireframe,
            dragging: self.dragging,
        };
        if let Some((last, handle)) = self.last_frame.borrow().as_ref()
            && *last == key
        {
            return handle.clone();
        }
        let (w, h, rgba) = if self.dragging {
            self.drag_frame(vp)
        } else {
            self.rest_frame(vp)
        };
        let handle = cosmic::widget::image::Handle::from_rgba(w, h, rgba);
        *self.last_frame.borrow_mut() = Some((key, handle.clone()));
        handle
    }

    fn drag_frame(&self, vp: (f32, f32)) -> (u32, u32, Vec<u8>) {
        let (mesh, normals) = if self.norm.tris.len() > DRAG_SIMPLIFY_ABOVE {
            let simple = self
                .drag_mesh
                .get_or_init(|| simplified(&self.norm, DRAG_GRID));
            (simple, None)
        } else {
            (&self.norm, Some(self.normals.as_slice()))
        };
        raster::render_shaded(mesh, normals, &self.camera, vp, self.wireframe).frame
    }

    /// A resting frame of `vp` pixels, supersampled as far as the last
    /// resting frame's cost says its budget allows. With no earlier
    /// frame to go by, it is drawn plain first and drawn again finer only
    /// if the plain one's cost leaves room.
    fn rest_frame(&self, vp: (f32, f32)) -> (u32, u32, Vec<u8>) {
        let start = std::time::Instant::now();
        let history = self.rest_cost.get();
        let samples = history.map_or(1.0, |c| affordable_samples(&c, std::time::Duration::ZERO));
        let frame = self.sampled_frame(vp, samples);
        let Some(plain) = self.rest_cost.get().filter(|_| history.is_none()) else {
            return frame;
        };
        match affordable_samples(&plain, start.elapsed()) {
            finer if finer > 1.0 => self.sampled_frame(vp, finer),
            _ => frame,
        }
    }

    /// `vp` drawn at `samples` per pixel side and averaged down to `vp`,
    /// its cost recorded in `rest_cost`.
    fn sampled_frame(&self, vp: (f32, f32), samples: f32) -> (u32, u32, Vec<u8>) {
        let big = ((vp.0 * samples).round(), (vp.1 * samples).round());
        let r = raster::render_shaded(
            &self.norm,
            Some(&self.normals),
            &self.camera,
            big,
            self.wireframe,
        );
        self.rest_cost.set(Some(FrameCost {
            setup: r.setup,
            fill: r.fill,
            samples,
        }));
        let (w, h, rgba) = r.frame;
        let target = (vp.0.max(1.0) as u32, vp.1.max(1.0) as u32);
        if samples > 1.0 && w >= target.0 && h >= target.1 {
            (
                target.0,
                target.1,
                raster::downsample(&rgba, (w, h), target),
            )
        } else {
            (w, h, rgba)
        }
    }
}

/// Physical pixels of a view `logical` units in size at `scale` pixels per
/// unit.
pub fn physical_size(logical: (f32, f32), scale: f32) -> (f32, f32) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (
        (logical.0 * scale).round().max(1.0),
        (logical.1 * scale).round().max(1.0),
    )
}

/// Vertex clustering: snap every vertex to a grid of `cells_per_unit`, drop
/// triangles that collapse to an edge or a point, and keep one copy of
/// triangles that collapse onto each other. Each cell takes the position of
/// the first vertex seen in it, so surfaces stay where they were.
fn simplified(mesh: &Mesh, cells_per_unit: f32) -> Mesh {
    let mut cell_vertex: std::collections::HashMap<[i32; 3], [f32; 3]> =
        std::collections::HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let mut tris = Vec::new();
    for tri in &mesh.tris {
        let cells = tri.map(|v| v.map(|x| (x * cells_per_unit).floor() as i32));
        if cells[0] == cells[1] || cells[1] == cells[2] || cells[0] == cells[2] {
            continue;
        }
        let mut key = cells;
        key.sort();
        if !seen.insert(key) {
            continue;
        }
        tris.push([0, 1, 2].map(|i| *cell_vertex.entry(cells[i]).or_insert(tri[i])));
    }
    Mesh { tris }
}

/// Width and height of the drawn model in a `viewport` render of the
/// starting view; `None` when nothing is drawn.
#[cfg(test)]
pub(crate) fn ink_size(state: &State, viewport: (f32, f32)) -> Option<(u32, u32)> {
    let (w, h, rgba) = raster::render_mesh(&state.norm, &state.camera, viewport, false);
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if rgba[i..i + 4] != raster::BG {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    (x0 <= x1).then(|| (x1 - x0 + 1, y1 - y0 + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Registry;
    use crate::viewers::{image, text};

    fn state_with(tris: usize) -> State {
        State::new(Mesh {
            tris: (0..tris)
                .map(|i| [[i as f32, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 1.0]])
                .collect(),
        })
    }

    fn longest_side_fraction(mesh: &Mesh, cam: &Camera, vp: (f32, f32)) -> f32 {
        let (lo, hi) = parse::bounds(mesh.tris.iter().flatten().map(|v| {
            let (x, y, _) = cam.project(*v, vp).unwrap();
            [x, y]
        }));
        (hi[0] - lo[0]).max(hi[1] - lo[1]) / vp.0.min(vp.1)
    }

    #[test]
    fn starting_view_fills_the_window_for_any_shape_of_model() {
        let shapes: [(&str, Vec<[[f32; 3]; 3]>); 3] = [
            (
                "cube",
                vec![
                    [[0., 0., 0.], [4., 0., 0.], [4., 4., 4.]],
                    [[0., 4., 0.], [0., 0., 4.], [4., 4., 0.]],
                ],
            ),
            ("bar", vec![[[0., 0., 0.], [40., 0., 0.], [40., 1., 1.]]]),
            (
                "sheet",
                vec![
                    [[0., 0., 0.], [20., 0., 0.], [20., 20., 0.1]],
                    [[0., 0., 0.], [0., 20., 0.], [20., 20., 0.1]],
                ],
            ),
        ];
        for (name, tris) in shapes {
            let st = State::new(Mesh { tris });
            for vp in [(1000.0, 1000.0), (1400.0, 500.0), (450.0, 560.0)] {
                let f = longest_side_fraction(&st.norm, &st.home, vp);
                // Scaled by the short side, so the fraction is window-shape independent.
                assert!(
                    (FIT_FILL - 0.02..=FIT_FILL + 0.02).contains(&f),
                    "{name} {vp:?}: {f}"
                );
            }
        }
    }

    #[test]
    fn starting_view_centers_lopsided_and_deep_models() {
        let models: [(&str, Vec<[[f32; 3]; 3]>); 3] = [
            // Big triangle in one corner of its bounding box, tiny one opposite.
            (
                "corner",
                vec![
                    [[0., 0., 0.], [10., 0., 0.], [0., 10., 0.]],
                    [[10., 10., 10.], [10., 9., 10.], [9., 10., 10.]],
                ],
            ),
            // Long along the view axis: perspective enlarges the near end.
            ("deep", vec![[[0., 0., 0.], [1., 0., 0.], [1., 1., 30.]]]),
            (
                "fox-like",
                vec![
                    [[0., 0., 0.], [12., 0., 0.], [12., 5., 3.]],
                    [[10., 0., 0.], [14., 6., 1.], [11., 8., 4.]],
                ],
            ),
        ];
        let vp = (1000.0, 1000.0);
        for (name, tris) in models {
            let st = State::new(Mesh { tris });
            let (lo, hi) = parse::bounds(st.norm.tris.iter().flatten().map(|v| {
                let (x, y, _) = st.home.project(*v, vp).unwrap();
                [x, y]
            }));
            for i in 0..2 {
                let mid = (lo[i] + hi[i]) / 2.0;
                assert!(
                    (mid - 500.0).abs() < 15.0,
                    "{name} axis {i} centered at {mid}"
                );
            }
        }
    }

    #[test]
    fn reset_view_returns_to_the_framed_start() {
        let mut st = state_with(3);
        let home = st.home;
        st.camera.rotate(40.0, -25.0);
        st.camera.dolly(0.5);
        assert_ne!(st.camera, home);
        st.reset_view();
        assert_eq!(st.camera, home);
    }

    #[test]
    fn supports_stl_mimes_and_extension() {
        let v = MeshViewer;
        for essence in ["model/stl", "model/x-stl-binary", "model/x-stl-ascii"] {
            let m: Mime = essence.parse().unwrap();
            assert_eq!(v.supports(&m, Path::new("/x/a.stl")), Rank::Preferred);
        }
        // File managers often sniff ASCII STL as text/plain; .stl still claims.
        let t: Mime = "text/plain".parse().unwrap();
        assert_eq!(v.supports(&t, Path::new("/x/a.stl")), Rank::Preferred);
        assert_eq!(v.supports(&t, Path::new("/x/A.STL")), Rank::Preferred);
    }

    #[test]
    fn supports_gltf_mimes_and_extensions() {
        let v = MeshViewer;
        for essence in ["model/gltf+json", "model/gltf-binary"] {
            let m: Mime = essence.parse().unwrap();
            assert_eq!(v.supports(&m, Path::new("/x/a.bin")), Rank::Preferred);
        }
        // A sniffed application/json .gltf, and a .glb sniffed as octet-stream
        let j: Mime = "application/json".parse().unwrap();
        assert_eq!(v.supports(&j, Path::new("/x/a.gltf")), Rank::Preferred);
        let o: Mime = "application/octet-stream".parse().unwrap();
        assert_eq!(v.supports(&o, Path::new("/x/A.GLB")), Rank::Preferred);
        // Plain JSON must not be hijacked
        assert_eq!(v.supports(&j, Path::new("/x/a.json")), Rank::None);
    }

    #[cfg(feature = "step-occt")]
    #[test]
    fn supports_step_mime_and_extensions() {
        let v = MeshViewer;
        let m: Mime = "model/step".parse().unwrap();
        assert_eq!(v.supports(&m, Path::new("/x/a.bin")), Rank::Preferred);
        let t: Mime = "text/plain".parse().unwrap();
        for name in ["/x/a.step", "/x/a.STP"] {
            assert_eq!(v.supports(&t, Path::new(name)), Rank::Preferred);
        }
    }

    #[cfg(not(feature = "step-occt"))]
    #[test]
    fn step_is_unclaimed_without_the_step_occt_feature() {
        let t: Mime = "text/plain".parse().unwrap();
        assert_eq!(MeshViewer.supports(&t, Path::new("/x/a.step")), Rank::None);
    }

    #[test]
    fn ignores_non_stl() {
        let v = MeshViewer;
        let png: Mime = "image/png".parse().unwrap();
        assert_eq!(v.supports(&png, Path::new("/x/a.png")), Rank::None);
        let txt: Mime = "text/plain".parse().unwrap();
        assert_eq!(v.supports(&txt, Path::new("/x/a.txt")), Rank::None);
    }

    #[test]
    fn registry_routes_stl_to_mesh_png_to_image_txt_to_text() {
        // Same order as the app registry: mesh first so its .stl extension
        // claim outranks image/text fallbacks.
        let mut r = Registry::new();
        r.register(Box::new(MeshViewer));
        r.register(Box::new(image::ImageViewer));
        r.register(Box::new(text::TextViewer));

        let stl: Mime = "model/stl".parse().unwrap();
        assert_eq!(r.select(&stl, Path::new("/x/a.stl")).unwrap().0, "mesh");
        // Sniffed text/plain + .stl extension still routes to mesh
        let sniffed: Mime = "text/plain".parse().unwrap();
        assert_eq!(r.select(&sniffed, Path::new("/x/a.stl")).unwrap().0, "mesh");
        let png: Mime = "image/png".parse().unwrap();
        assert_eq!(r.select(&png, Path::new("/x/a.png")).unwrap().0, "image");
        let txt: Mime = "text/plain".parse().unwrap();
        assert_eq!(r.select(&txt, Path::new("/x/a.txt")).unwrap().0, "text");
    }

    /// Axis-aligned cube, -1..1 on every axis, as two triangles per face.
    fn cube() -> Mesh {
        let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ];
        let corner = |n: [f32; 3], u: [f32; 3], v: [f32; 3], a: f32, b: f32| {
            [0, 1, 2].map(|i| n[i] + a * u[i] + b * v[i])
        };
        let mut tris = Vec::new();
        for (n, u, v) in faces {
            let [p00, p10, p11, p01] = [
                corner(n, u, v, -1.0, -1.0),
                corner(n, u, v, 1.0, -1.0),
                corner(n, u, v, 1.0, 1.0),
                corner(n, u, v, -1.0, 1.0),
            ];
            tris.push([p00, p10, p11]);
            tris.push([p00, p11, p01]);
        }
        Mesh { tris }
    }

    /// Bounding box of the non-background pixels: (width, height).
    fn ink_size(w: u32, h: u32, rgba: &[u8]) -> (u32, u32) {
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                if rgba[i..i + 4] != raster::BG {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
            }
        }
        assert!(x0 <= x1, "nothing drawn");
        (x1 - x0 + 1, y1 - y0 + 1)
    }

    #[test]
    fn a_cube_face_stays_square_in_any_window_shape() {
        let camera = Camera {
            yaw: 0.0,
            pitch: 0.0,
            ..Camera::default()
        };
        let cube = cube();
        for viewport in [(200.0, 400.0), (400.0, 200.0), (300.0, 300.0)] {
            let (w, h, rgba) = raster::render_mesh(&cube, &camera, viewport, false);
            let (ink_w, ink_h) = ink_size(w, h, &rgba);
            assert!(
                ink_w.abs_diff(ink_h) <= 2,
                "front face drawn {ink_w}x{ink_h} in a {w}x{h} window"
            );
        }
    }

    #[test]
    fn default_view_shows_three_faces_of_a_cube() {
        let st = State::new(cube());
        let (_, _, rgba) = raster::render_mesh(&st.norm, &st.camera, (300.0, 300.0), false);
        let mut shades = std::collections::HashSet::new();
        for px in rgba.chunks_exact(4) {
            if px != raster::BG {
                shades.insert([px[0], px[1], px[2]]);
            }
        }
        assert_eq!(
            shades.len(),
            3,
            "a three-quarter view shows front, side and top in 3 shades"
        );
    }

    /// Rippled 2×2 sheet tessellated into `n`×`n` squares (2·n² triangles):
    /// at n = 800 every edge is shorter than a pixel of the drag viewport,
    /// like the fillets and text of a detailed CAD part.
    fn rippled_sheet(n: usize) -> Mesh {
        let at = |i: usize, j: usize| {
            let (x, z) = (
                2.0 * i as f32 / n as f32 - 1.0,
                2.0 * j as f32 / n as f32 - 1.0,
            );
            [x, 0.15 * (5.0 * x).sin() * (5.0 * z).sin(), z]
        };
        let mut tris = Vec::new();
        for i in 0..n {
            for j in 0..n {
                tris.push([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
                tris.push([at(i, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
        Mesh { tris }
    }

    #[test]
    fn dense_mesh_drags_with_far_fewer_triangles() {
        let dense = rippled_sheet(800);
        let simple = simplified(&dense, DRAG_GRID);
        assert!(
            simple.tris.len() < dense.tris.len() / 3,
            "{} triangles left of {}",
            simple.tris.len(),
            dense.tris.len()
        );
    }

    #[test]
    fn simplified_drag_frame_matches_the_full_mesh() {
        let mut st = State::new(rippled_sheet(800));
        st.set_dragging(true);
        let vp = (480.0, 600.0);
        let lod = (
            (vp.0 * LOD_SCALE).max(LOD_MIN),
            (vp.1 * LOD_SCALE).max(LOD_MIN),
        );
        let (_, _, full) = raster::render_mesh(&st.norm, &st.camera, lod, false);
        let cosmic::widget::image::Handle::Rgba { pixels, .. } = st.render(vp, 1.0) else {
            panic!("expected rgba handle");
        };
        let off = full
            .chunks_exact(4)
            .zip(pixels.chunks_exact(4))
            .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 12))
            .count();
        assert!(
            off * 100 < full.len() / 4,
            "{off} of {} pixels differ from the full mesh",
            full.len() / 4
        );
    }

    #[test]
    fn coarse_mesh_survives_simplification_intact() {
        let norm = cube().normalized();
        assert_eq!(simplified(&norm, DRAG_GRID).tris, norm.tris);
    }

    #[test]
    fn unchanged_view_reuses_the_last_frame() {
        let mut st = state_with(3);
        let first = st.render((64.0, 64.0), 1.0);
        assert_eq!(st.render((64.0, 64.0), 1.0).id(), first.id());
        st.camera.rotate(10.0, 0.0);
        let turned = st.render((64.0, 64.0), 1.0);
        assert_ne!(turned.id(), first.id(), "a new camera must redraw");
        st.wireframe = true;
        assert_ne!(
            st.render((64.0, 64.0), 1.0).id(),
            turned.id(),
            "wireframe must redraw"
        );
        assert_ne!(
            st.render((32.0, 64.0), 1.0).id(),
            turned.id(),
            "a resize must redraw"
        );
    }

    #[test]
    fn render_while_dragging_returns_smaller_handle() {
        let mut st = state_with(2);
        st.set_dragging(true);
        match st.render((400.0, 300.0), 1.0) {
            cosmic::widget::image::Handle::Rgba { width, height, .. } => {
                // each dimension ≈ LOD_SCALE × viewport (0.4 × 400, 0.4 × 300)
                assert_eq!(width, ((400.0 * LOD_SCALE) as u32));
                assert_eq!(height, ((300.0 * LOD_SCALE) as u32));
            }
            other => panic!("expected rgba handle, got {other:?}"),
        }
    }

    #[test]
    fn render_drag_lod_floors_at_lod_min() {
        let mut st = state_with(1);
        st.set_dragging(true);
        match st.render((80.0, 60.0), 1.0) {
            cosmic::widget::image::Handle::Rgba { width, height, .. } => {
                assert_eq!((width, height), (LOD_MIN as u32, LOD_MIN as u32));
            }
            other => panic!("expected rgba handle, got {other:?}"),
        }
    }

    fn handle_size(handle: cosmic::widget::image::Handle) -> (u32, u32) {
        match handle {
            cosmic::widget::image::Handle::Rgba { width, height, .. } => (width, height),
            other => panic!("expected rgba handle, got {other:?}"),
        }
    }

    #[test]
    fn a_resting_frame_has_the_displays_physical_pixels() {
        let mut st = state_with(1);
        assert_eq!(handle_size(st.render((480.0, 600.0), 1.25)), (600, 750));
        assert_eq!(handle_size(st.render((480.0, 600.0), 1.0)), (480, 600));
        // Dragging keeps its reduced viewport, taken from the logical size.
        st.set_dragging(true);
        assert_eq!(
            handle_size(st.render((480.0, 600.0), 1.25)),
            ((480.0 * LOD_SCALE) as u32, (600.0 * LOD_SCALE) as u32)
        );
    }

    /// Pixels of `rgba` that are neither background nor `face`.
    fn blends(rgba: &[u8], face: [u8; 4]) -> usize {
        rgba.chunks_exact(4)
            .filter(|p| *p != raster::BG && *p != face)
            .count()
    }

    #[test]
    fn a_resting_frame_blends_its_edges_into_the_background() {
        // One triangle lit evenly: drawn plain, every pixel is either the
        // face or the background.
        let mut st = State::new(Mesh {
            tris: vec![[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]],
        });
        st.set_dragging(true);
        let cosmic::widget::image::Handle::Rgba { pixels: plain, .. } =
            st.render((300.0, 300.0), 1.0)
        else {
            panic!("expected rgba handle");
        };
        let face: [u8; 4] = plain
            .chunks_exact(4)
            .find(|p| *p != raster::BG)
            .expect("triangle drawn")
            .try_into()
            .unwrap();
        assert_eq!(blends(&plain, face), 0, "a plain frame has no blends");
        st.set_dragging(false);
        let cosmic::widget::image::Handle::Rgba { pixels, .. } = st.render((120.0, 120.0), 1.0)
        else {
            panic!("expected rgba handle");
        };
        assert!(
            st.rest_samples() > Some(1.0),
            "a one-triangle frame is cheap"
        );
        // The edges are lines of partly covered pixels.
        assert!(
            blends(&pixels, face) > 100,
            "{} blended pixels",
            blends(&pixels, face)
        );
    }

    #[test]
    fn a_frame_too_slow_to_supersample_is_drawn_plain() {
        let ms = std::time::Duration::from_millis;
        let cheap = FrameCost {
            setup: ms(5),
            fill: ms(10),
            samples: 1.0,
        };
        assert_eq!(affordable_samples(&cheap, ms(0)), 2.0);
        // 150 ms floor: x2 would be 5 + 40·4 = 165 ms, x1.5 is 95 ms.
        let middling = FrameCost {
            fill: ms(40),
            ..cheap
        };
        assert_eq!(affordable_samples(&middling, ms(0)), 1.5);
        // Time already spent on the frame counts against it.
        assert_eq!(affordable_samples(&middling, ms(60)), 1.0);
        // A heavy part may spend three plain frames, up to 400 ms.
        let heavy = FrameCost {
            setup: ms(40),
            fill: ms(90),
            samples: 1.0,
        };
        assert_eq!(affordable_samples(&heavy, ms(0)), 1.5);
        let huge = FrameCost {
            fill: ms(300),
            ..heavy
        };
        assert_eq!(affordable_samples(&huge, ms(0)), 1.0);
        // A cost measured at x2 is scaled back down to price x1.5.
        let measured_fine = FrameCost {
            setup: ms(5),
            fill: ms(160),
            samples: 2.0,
        };
        assert_eq!(affordable_samples(&measured_fine, ms(0)), 1.5);
    }

    #[test]
    fn render_full_uses_viewport_dims() {
        let st = state_with(1);
        match st.render((64.0, 64.0), 1.0) {
            cosmic::widget::image::Handle::Rgba {
                width,
                height,
                pixels,
                ..
            } => {
                assert_eq!((width, height), (64, 64));
                assert_eq!(pixels.len(), 64 * 64 * 4);
            }
            other => panic!("expected rgba handle, got {other:?}"),
        }
    }
}
