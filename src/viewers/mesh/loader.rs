// SPDX-License-Identifier: GPL-3.0-only

//! Format loaders: each turns a file into the triangle soup the one shared
//! renderer draws. Adding a format means adding a `MeshLoader` to `LOADERS`.

use super::gltf_loader::GltfLoader;
use super::obj_loader::ObjLoader;
use super::ply_loader::PlyLoader;
use super::threemf_loader::ThreeMfLoader;
use super::parse::Mesh;
#[cfg(feature = "step-occt")]
use super::step_loader::StepLoader;
use crate::viewers::load::CancelToken;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

/// A loaded mesh plus, when the file was not shown in full, what is missing.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub mesh: Mesh,
    /// Shown with the model, e.g. "partial: 12 of 355 solids complete".
    pub note: Option<String>,
}

pub trait MeshLoader: Sync {
    /// Lowercase file extensions this loader claims, without the dot.
    fn extensions(&self) -> &'static [&'static str];
    /// MIME essences this loader claims.
    fn mimes(&self) -> &'static [&'static str];
    /// Whether `head` (the first bytes of a file) is this format. Used only
    /// when the extension is not recognized.
    fn sniff(&self, head: &[u8]) -> bool;
    /// Formats whose parse cost is not bounded by the file size (external
    /// buffers, tessellation) always load off the UI thread.
    fn always_async(&self) -> bool {
        false
    }
    /// Whether the file's up axis is Z, the CAD and 3D-printing convention.
    /// The viewer is Y-up, so these files are turned to stand on their base.
    fn z_up(&self) -> bool;
    /// Parse `path` into triangles, giving up once `cancel` is set. A
    /// loader that stops early says what was left out in the note. Errors
    /// are short human-readable reasons.
    fn load_cancellable(&self, path: &Path, cancel: &CancelToken) -> Result<Loaded, String>;
    /// `load_cancellable` for a still thumbnail: a loader with a cheaper,
    /// coarser mode (STEP's coarse tessellation) uses it here.
    fn load_for_thumbnail(&self, path: &Path, cancel: &CancelToken) -> Result<Loaded, String> {
        self.load_cancellable(path, cancel)
    }
}

pub struct StlLoader;

impl MeshLoader for StlLoader {
    fn extensions(&self) -> &'static [&'static str] {
        &["stl"]
    }
    fn mimes(&self) -> &'static [&'static str] {
        &[
            "model/stl",
            "model/x.stl-binary",
            "model/x.stl-ascii",
            "model/x-stl-binary",
            "model/x-stl-ascii",
            "application/vnd.ms-pki.stl",
        ]
    }
    fn sniff(&self, head: &[u8]) -> bool {
        head.starts_with(b"solid")
    }
    fn z_up(&self) -> bool {
        true
    }
    /// STL parses in one bounded pass, so there is nothing to cancel.
    fn load_cancellable(&self, path: &Path, _cancel: &CancelToken) -> Result<Loaded, String> {
        Mesh::from_stl(path).map(|mesh| Loaded { mesh, note: None })
    }
}

static LOADERS: &[&dyn MeshLoader] = &[
    &StlLoader,
    &GltfLoader,
    &ThreeMfLoader,
    &ObjLoader,
    &PlyLoader,
    #[cfg(feature = "step-occt")]
    &StepLoader,
];

/// The loader claiming this MIME essence or file extension.
pub fn claimed_by(mime_essence: &str, path: &Path) -> Option<&'static dyn MeshLoader> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    LOADERS
        .iter()
        .copied()
        .find(|l| l.mimes().contains(&mime_essence))
        .or_else(|| {
            let ext = ext?;
            LOADERS
                .iter()
                .copied()
                .find(|l| l.extensions().contains(&ext.as_str()))
        })
}

/// Loader for `path`: by extension, else by content sniff, else STL (a
/// mesh viewer launched on an extensionless MIME-claimed file expects STL).
fn loader_for_path(path: &Path) -> &'static dyn MeshLoader {
    if let Some(l) = claimed_by("", path) {
        return l;
    }
    let mut head = [0u8; 32];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    LOADERS
        .iter()
        .copied()
        .find(|l| l.sniff(&head[..n]))
        .unwrap_or(&StlLoader)
}

/// Whether loading `path` (of `len` bytes) belongs off the UI thread.
pub fn prefers_async(path: &Path, len: u64) -> bool {
    len > super::PARSE_ASYNC_ABOVE || loader_for_path(path).always_async()
}

/// Load any supported mesh format. A panic inside a format library (a
/// hostile file reaching an unchecked index) becomes an error.
pub fn load(path: &Path) -> Result<Mesh, String> {
    load_noted(path).map(|l| l.mesh)
}

/// `load`, keeping the loader's note about a partial result.
pub fn load_noted(path: &Path) -> Result<Loaded, String> {
    load_cancellable(path, &CancelToken::default())
}

/// `load_noted` that stops early, with an error, once `cancel` is set.
/// Every format passes through here: triangles the viewer cannot draw are
/// dropped, and Z-up formats are turned Y-up.
pub fn load_cancellable(path: &Path, cancel: &CancelToken) -> Result<Loaded, String> {
    load_with(path, |l| l.load_cancellable(path, cancel))
}

/// `load_cancellable` through each loader's thumbnail mode.
pub fn load_for_thumbnail(path: &Path, cancel: &CancelToken) -> Result<Loaded, String> {
    load_with(path, |l| l.load_for_thumbnail(path, cancel))
}

fn load_with(
    path: &Path,
    load: impl FnOnce(&'static dyn MeshLoader) -> Result<Loaded, String>,
) -> Result<Loaded, String> {
    let loader = loader_for_path(path);
    let mut loaded = match catch_unwind(AssertUnwindSafe(|| load(loader))) {
        Ok(result) => result?,
        Err(_) => return Err("file could not be read safely".to_string()),
    };
    let tris = &mut loaded.mesh.tris;
    drop_undrawable(tris);
    if tris.is_empty() {
        return Err("no drawable triangles".to_string());
    }
    if loader.z_up() {
        for t in tris.iter_mut() {
            *t = t.map(z_up_to_y_up);
        }
    }
    Ok(loaded)
}

/// Largest coordinate kept. Past it a value is junk in any real model, and
/// squaring it while framing the view would overflow `f32`.
const MAX_COORDINATE: f32 = 1e12;

/// Drops triangles with a non-finite or absurdly large coordinate: one such
/// vertex would make the bounding box infinite and scale the model to nothing.
pub fn drop_undrawable(tris: &mut Vec<[[f32; 3]; 3]>) {
    tris.retain(|t| t.iter().flatten().all(|c| c.abs() <= MAX_COORDINATE));
}

/// Rotates -90° about X (a proper rotation, so winding is kept): a Z-up
/// part stands on its base and the orbit's yaw turns it like a turntable.
fn z_up_to_y_up([x, y, z]: [f32; 3]) -> [f32; 3] {
    [x, z, -y]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_and_mime_claims_route_to_the_right_loader() {
        let gltf = claimed_by("model/gltf+json", Path::new("/x/a.bin")).unwrap();
        assert!(gltf.extensions().contains(&"gltf"));
        let glb = claimed_by("model/gltf-binary", Path::new("/x/a.bin")).unwrap();
        assert!(glb.extensions().contains(&"glb"));
        let stl = claimed_by("text/plain", Path::new("/x/A.STL")).unwrap();
        assert!(stl.extensions().contains(&"stl"));
        assert!(claimed_by("image/png", Path::new("/x/a.png")).is_none());
        assert!(claimed_by("text/plain", Path::new("/x/a.txt")).is_none());
    }

    #[test]
    fn undrawable_triangles_are_dropped() {
        let mut tris = vec![
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            [[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            [[0.0, 0.0, 0.0], [f32::INFINITY, 0.0, 0.0], [0.0, 1.0, 0.0]],
            [[0.0, 0.0, 0.0], [0.0, -1e20, 0.0], [0.0, 1.0, 0.0]],
            [[0.0, 0.0, 0.0], [0.0, 0.0, MAX_COORDINATE], [0.0, 1.0, 0.0]],
        ];
        drop_undrawable(&mut tris);
        assert_eq!(tris.len(), 2);
    }

    #[test]
    fn unreadable_path_is_an_error_not_a_panic() {
        assert!(load(Path::new("/nonexistent/dir/a.glb")).is_err());
        assert!(load(Path::new("/nonexistent/dir/a")).is_err());
    }
}
