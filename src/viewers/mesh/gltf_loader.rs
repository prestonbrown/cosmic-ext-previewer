// SPDX-License-Identifier: GPL-3.0-only

//! glTF 2.0 (.gltf with external or data-URI buffers, and .glb): every
//! scene's node tree is flattened, with transforms applied, into one
//! triangle soup. Materials and textures are ignored.

use super::loader::{Loaded, MeshLoader};
use super::parse::{MAX_FILE_BYTES, MAX_TRIANGLES, Mesh};
use crate::viewers::load::CancelToken;
use base64::Engine;
use gltf::mesh::Mode;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Node-tree depth limit; hostile files can nest (or cycle) arbitrarily.
const MAX_NODE_DEPTH: usize = 64;
/// Total node visits across all scenes.
const MAX_NODE_VISITS: usize = 200_000;
/// Vertices and indices read across all node visits. Each visit re-reads its
/// primitives' accessors whole, so instancing a large accessor that emits few
/// triangles costs work the triangle cap does not see. A file that stays
/// under the triangle cap reads a few vertex references per triangle.
const MAX_VERTEX_WORK: usize = 4 * 3 * MAX_TRIANGLES;
/// Sum of all external and embedded buffer bytes.
const MAX_TOTAL_BUFFER_BYTES: u64 = 4 * MAX_FILE_BYTES;

pub struct GltfLoader;

impl MeshLoader for GltfLoader {
    fn extensions(&self) -> &'static [&'static str] {
        &["gltf", "glb"]
    }
    fn mimes(&self) -> &'static [&'static str] {
        &["model/gltf+json", "model/gltf-binary"]
    }
    fn sniff(&self, head: &[u8]) -> bool {
        head.starts_with(b"glTF") || head.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
    }
    fn always_async(&self) -> bool {
        true
    }
    /// glTF is Y-up by specification.
    fn z_up(&self) -> bool {
        false
    }
    fn load_cancellable(&self, path: &Path, cancel: &CancelToken) -> Result<Loaded, String> {
        load_gltf(path, cancel).map(|mesh| Loaded { mesh, note: None })
    }
}

/// Shared by every node visit of one load.
struct Walk<'a> {
    buffers: &'a [Vec<u8>],
    cancel: &'a CancelToken,
    tris: Vec<[[f32; 3]; 3]>,
    visits: usize,
    work: usize,
}

fn load_gltf(path: &Path, cancel: &CancelToken) -> Result<Mesh, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_FILE_BYTES {
        return Err(format!("file too large: {len}"));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let gltf::Gltf { document, blob } =
        gltf::Gltf::from_slice(&bytes).map_err(|e| format!("not a valid glTF file: {e}"))?;
    drop(bytes);
    let buffers = load_buffers(&document, blob, path.parent())?;
    check_views(&document, &buffers)?;

    let mut roots: Vec<gltf::Node> = Vec::new();
    for scene in document.scenes() {
        roots.extend(scene.nodes());
    }
    if roots.is_empty() {
        // No scene declared: treat every node that is nobody's child as a root.
        let mut is_child = vec![false; document.nodes().len()];
        for node in document.nodes() {
            for child in node.children() {
                is_child[child.index()] = true;
            }
        }
        roots.extend(document.nodes().filter(|n| !is_child[n.index()]));
    }
    let mut w = Walk {
        buffers: &buffers,
        cancel,
        tris: Vec::new(),
        visits: 0,
        work: 0,
    };
    for root in roots {
        walk(&root, IDENTITY, 0, &mut w)?;
    }
    let tris = w.tris;
    if tris.is_empty() {
        return Err("no triangles".to_string());
    }
    Ok(Mesh { tris })
}

type Mat4 = [[f32; 4]; 4];
const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// `a * b` for column-major matrices (glTF layout): applies `b` first.
fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [[0.0f32; 4]; 4];
    for (col, out_col) in out.iter_mut().enumerate() {
        for (row, cell) in out_col.iter_mut().enumerate() {
            *cell = (0..4).map(|k| a[k][row] * b[col][k]).sum();
        }
    }
    out
}

fn transform_point(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for (row, o) in out.iter_mut().enumerate() {
        *o = m[0][row] * p[0] + m[1][row] * p[1] + m[2][row] * p[2] + m[3][row];
    }
    out
}

fn walk(node: &gltf::Node, parent: Mat4, depth: usize, w: &mut Walk) -> Result<(), String> {
    if depth > MAX_NODE_DEPTH {
        return Err("node hierarchy too deep".to_string());
    }
    if w.cancel.is_cancelled() {
        return Err("cancelled".to_string());
    }
    w.visits += 1;
    if w.visits > MAX_NODE_VISITS {
        return Err("too many nodes".to_string());
    }
    let world = mul(&parent, &node.transform().matrix());
    if let Some(mesh) = node.mesh() {
        for prim in mesh.primitives() {
            append_primitive(&prim, &world, w)?;
        }
    }
    for child in node.children() {
        walk(&child, world, depth + 1, w)?;
    }
    Ok(())
}

fn append_primitive(prim: &gltf::Primitive, world: &Mat4, w: &mut Walk) -> Result<(), String> {
    if !matches!(
        prim.mode(),
        Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
    ) {
        return Ok(());
    }
    let Some(pos_accessor) = prim.get(&gltf::Semantic::Positions) else {
        return Ok(());
    };
    let max_refs = MAX_TRIANGLES * 3;
    let refs = prim.indices().map_or(pos_accessor.count(), |a| a.count());
    if pos_accessor.count() > max_refs || refs > max_refs {
        return Err(format!("too many triangles: {refs} vertex references"));
    }
    w.work += pos_accessor.count() + refs;
    if w.work > MAX_VERTEX_WORK {
        return Err("too much geometry to read (instanced too many times)".to_string());
    }
    let buffers = w.buffers;
    let tris = &mut w.tris;
    let reader = prim.reader(|b| buffers.get(b.index()).map(Vec::as_slice));
    let Some(positions) = reader.read_positions() else {
        return Err("geometry data is missing or truncated".to_string());
    };
    let positions: Vec<[f32; 3]> = positions.map(|p| transform_point(world, p)).collect();
    let indices: Vec<u32> = match reader.read_indices() {
        Some(i) => i.into_u32().collect(),
        None => (0..positions.len() as u32).collect(),
    };
    let tri_count = match prim.mode() {
        Mode::Triangles => indices.len() / 3,
        _ => indices.len().saturating_sub(2),
    };
    if tris.len() + tri_count > MAX_TRIANGLES {
        return Err("too many triangles".to_string());
    }
    let vert = |i: u32| positions.get(i as usize).copied();
    for t in 0..tri_count {
        let (a, b, c) = match prim.mode() {
            Mode::Triangles => (indices[3 * t], indices[3 * t + 1], indices[3 * t + 2]),
            Mode::TriangleStrip if t % 2 == 0 => (indices[t], indices[t + 1], indices[t + 2]),
            Mode::TriangleStrip => (indices[t + 1], indices[t], indices[t + 2]),
            _ => (indices[0], indices[t + 1], indices[t + 2]),
        };
        if let (Some(a), Some(b), Some(c)) = (vert(a), vert(b), vert(c)) {
            tris.push([a, b, c]);
        }
    }
    Ok(())
}

fn load_buffers(
    document: &gltf::Document,
    mut blob: Option<Vec<u8>>,
    base: Option<&Path>,
) -> Result<Vec<Vec<u8>>, String> {
    let mut total = 0u64;
    let mut out = Vec::new();
    for buffer in document.buffers() {
        let declared = buffer.length() as u64;
        if declared > MAX_TOTAL_BUFFER_BYTES {
            return Err("buffers too large".to_string());
        }
        let mut data = match buffer.source() {
            gltf::buffer::Source::Bin => blob
                .take()
                .ok_or_else(|| "binary chunk is missing".to_string())?,
            gltf::buffer::Source::Uri(uri) => read_uri(uri, base, declared)?,
        };
        // Views are checked against the declared length, not what the
        // container or file happens to hold past it.
        data.truncate(buffer.length());
        if (data.len() as u64) < buffer.length() as u64 {
            return Err(format!(
                "buffer {} is shorter than declared ({} of {} bytes)",
                buffer.index(),
                data.len(),
                buffer.length()
            ));
        }
        total += data.len() as u64;
        if total > MAX_TOTAL_BUFFER_BYTES {
            return Err("buffers too large".to_string());
        }
        out.push(data);
    }
    Ok(out)
}

/// Bytes of buffer `uri`, at most `declared` of them. A file path must name
/// a regular file inside `base` (the glTF's own directory) once `..` and
/// symlinks are resolved; devices, FIFOs and anything outside are refused.
fn read_uri(uri: &str, base: Option<&Path>, declared: u64) -> Result<Vec<u8>, String> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, payload) = rest
            .split_once(";base64,")
            .ok_or_else(|| "unsupported embedded buffer encoding".to_string())?;
        // Bound the decode before allocating: base64 expands by 4/3.
        if payload.len() as u64 > MAX_FILE_BYTES * 4 / 3 + 4 {
            return Err("embedded buffer too large".to_string());
        }
        return base64::engine::general_purpose::STANDARD
            .decode(payload)
            .map_err(|e| format!("bad embedded buffer: {e}"));
    }
    if uri.contains("://") {
        return Err(format!("remote buffer not loaded: {uri}"));
    }
    let rel = percent_decode(uri);
    let rel_path = Path::new(&rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| matches!(c, Component::Prefix(_)))
    {
        return Err(format!("absolute buffer path not loaded: {rel}"));
    }
    let outside = || format!("buffer path outside the model's folder not loaded: {rel}");
    if rel_path.components().any(|c| c == Component::ParentDir) {
        return Err(outside());
    }
    let dir = std::fs::canonicalize(base.unwrap_or(Path::new(".")))
        .map_err(|e| format!("cannot resolve the model's folder: {e}"))?;
    let full: PathBuf = std::fs::canonicalize(dir.join(rel_path))
        .map_err(|_| format!("missing buffer file: {rel}"))?;
    if !full.starts_with(&dir) {
        return Err(outside());
    }
    // Checked before opening: opening a FIFO for reading blocks until a
    // writer appears.
    let meta = std::fs::metadata(&full).map_err(|_| format!("missing buffer file: {rel}"))?;
    let not_a_file = || format!("buffer that is not a regular file not loaded: {rel}");
    if !meta.is_file() {
        return Err(not_a_file());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!("buffer file too large: {rel}"));
    }
    let file = std::fs::File::open(&full).map_err(|e| format!("cannot read buffer {rel}: {e}"))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(not_a_file());
    }
    let mut data = Vec::new();
    file.take(declared.min(MAX_FILE_BYTES))
        .read_to_end(&mut data)
        .map_err(|e| format!("cannot read buffer {rel}: {e}"))?;
    Ok(data)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let (Some(hi), Some(lo)) = (hex(i + 1), hex(i + 2))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Every buffer view must lie inside its loaded buffer; the accessor readers
/// then bounds-check element ranges within the view.
fn check_views(document: &gltf::Document, buffers: &[Vec<u8>]) -> Result<(), String> {
    for view in document.views() {
        let buf = buffers
            .get(view.buffer().index())
            .ok_or_else(|| "view references a missing buffer".to_string())?;
        let end = (view.offset() as u64).checked_add(view.length() as u64);
        if end.is_none_or(|e| e > buf.len() as u64) {
            return Err("buffer view extends past its buffer".to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/mesh")
            .join(name)
    }

    fn load_gltf_plain(path: &Path) -> Result<Mesh, String> {
        load_gltf(path, &CancelToken::default())
    }

    #[test]
    fn external_bin_triangle() {
        let mesh = load_gltf_plain(&fixture("triangle.gltf")).unwrap();
        assert_eq!(mesh.tris.len(), 1);
        assert_eq!(mesh.bounds(), ([0.0, 0.0, 0.0], [1.0, 1.0, 0.0]));
    }

    #[test]
    fn glb_container_matches_gltf() {
        let mesh = load_gltf_plain(&fixture("triangle.glb")).unwrap();
        assert_eq!(mesh.tris.len(), 1);
        assert_eq!(mesh.bounds(), ([0.0, 0.0, 0.0], [1.0, 1.0, 0.0]));
    }

    #[test]
    fn node_transforms_are_flattened() {
        // Cube at the origin plus a x2-scaled cube under a +10 x parent.
        let mesh = load_gltf_plain(&fixture("scene.gltf")).unwrap();
        assert_eq!(mesh.tris.len(), 24);
        assert_eq!(mesh.bounds(), ([0.0, 0.0, 0.0], [12.0, 2.0, 2.0]));
    }

    #[test]
    fn triangle_strip_and_data_uri() {
        let mesh = load_gltf_plain(&fixture("strip.gltf")).unwrap();
        assert_eq!(mesh.tris.len(), 2);
        assert_eq!(mesh.bounds(), ([0.0, 0.0, 0.0], [1.0, 1.0, 0.0]));
    }

    #[test]
    fn missing_external_buffer_names_the_file() {
        let err = load_gltf_plain(&fixture("missing_bin.gltf")).unwrap_err();
        assert!(err.contains("nonexistent.bin"), "err was: {err}");
    }

    /// Hostile-input regressions: every case must return, as Err or as a
    /// harmless mesh, through the same entry point the app uses.
    mod hostile {
        use super::*;
        use crate::viewers::mesh::loader;

        fn tri_bin() -> Vec<u8> {
            let mut b = Vec::new();
            for c in [0f32, 0., 0., 1., 0., 0., 0., 1., 0.] {
                b.extend(c.to_le_bytes());
            }
            b
        }

        fn doc(buffer_len: usize, count: u64, extra_nodes: &str) -> String {
            format!(
                r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
                "nodes":[{{"mesh":0{extra_nodes}}}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "buffers":[{{"uri":"b.bin","byteLength":{buffer_len}}}],
                "bufferViews":[{{"buffer":0,"byteLength":{buffer_len}}}],
                "accessors":[{{"bufferView":0,"componentType":5126,"count":{count},"type":"VEC3","min":[0,0,0],"max":[1,1,0]}}]}}"#
            )
        }

        fn write(dir: &Path, json: &str, bin: &[u8]) -> PathBuf {
            fs::write(dir.join("b.bin"), bin).unwrap();
            let p = dir.join("m.gltf");
            fs::write(&p, json).unwrap();
            p
        }

        #[test]
        fn sane_baseline_loads() {
            let d = tempfile::tempdir().unwrap();
            let p = write(d.path(), &doc(36, 3, ""), &tri_bin());
            assert_eq!(loader::load(&p).unwrap().tris.len(), 1);
        }

        #[test]
        fn accessor_count_far_beyond_buffer_errs() {
            let d = tempfile::tempdir().unwrap();
            let p = write(d.path(), &doc(36, 4_000_000_000, ""), &tri_bin());
            assert!(loader::load(&p).is_err());
        }

        #[test]
        fn accessor_count_just_past_view_errs() {
            let d = tempfile::tempdir().unwrap();
            let p = write(d.path(), &doc(36, 4, ""), &tri_bin());
            assert!(loader::load(&p).is_err());
        }

        #[test]
        fn buffer_shorter_than_declared_errs() {
            let d = tempfile::tempdir().unwrap();
            let p = write(d.path(), &doc(36, 3, ""), &tri_bin()[..20]);
            let err = loader::load(&p).unwrap_err();
            assert!(err.contains("shorter than declared"), "err was: {err}");
        }

        #[test]
        fn view_past_end_of_buffer_errs() {
            let d = tempfile::tempdir().unwrap();
            let json = doc(36, 3, "").replace(
                r#""bufferViews":[{"buffer":0,"byteLength":36}]"#,
                r#""bufferViews":[{"buffer":0,"byteOffset":30,"byteLength":36}]"#,
            );
            let p = write(d.path(), &json, &tri_bin());
            assert!(loader::load(&p).is_err());
        }

        #[test]
        fn nan_and_infinite_positions_are_dropped() {
            let d = tempfile::tempdir().unwrap();
            let mut bin = Vec::new();
            for c in [f32::NAN, 0., 0., 1., 0., 0., 0., 1., 0.] {
                bin.extend(c.to_le_bytes());
            }
            let p = write(d.path(), &doc(36, 3, ""), &bin);
            assert!(loader::load(&p).is_err()); // only triangle dropped
            let mut bin = tri_bin();
            bin.extend(f32::INFINITY.to_le_bytes().iter().chain(&[0u8; 8]));
            bin.extend(tri_bin());
            let p = write(d.path(), &doc(84, 7, ""), &bin);
            // 7 vertices = 2 triangles; the second contains an infinity
            assert_eq!(loader::load(&p).unwrap().tris.len(), 1);
        }

        #[test]
        fn node_cycle_terminates() {
            let d = tempfile::tempdir().unwrap();
            let json = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
                "nodes":[{"children":[1]},{"children":[0]}]}"#;
            let p = d.path().join("c.gltf");
            fs::write(&p, json).unwrap();
            assert!(loader::load(&p).is_err());
        }

        #[test]
        fn deep_node_chain_errs() {
            let d = tempfile::tempdir().unwrap();
            let n = 5000;
            let nodes: Vec<String> = (0..n)
                .map(|i| {
                    if i + 1 < n {
                        format!(r#"{{"children":[{}]}}"#, i + 1)
                    } else {
                        r#"{"mesh":0}"#.to_string()
                    }
                })
                .collect();
            let json = format!(
                r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],"nodes":[{}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "buffers":[{{"uri":"b.bin","byteLength":36}}],
                "bufferViews":[{{"buffer":0,"byteLength":36}}],
                "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}}]}}"#,
                nodes.join(",")
            );
            let p = write(d.path(), &json, &tri_bin());
            let err = loader::load(&p).unwrap_err();
            assert!(err.contains("too deep"), "err was: {err}");
        }

        #[test]
        fn instancing_past_triangle_cap_errs() {
            // One 1-triangle mesh instanced by more nodes than the cap.
            let d = tempfile::tempdir().unwrap();
            let n = MAX_TRIANGLES + 1;
            // Parent with `n` children would trip the visit cap first; the
            // visit cap is also a valid refusal, so assert only on Err.
            let children: Vec<String> = (1..=n).map(|i| i.to_string()).collect();
            let mut nodes = vec![format!(r#"{{"children":[{}]}}"#, children.join(","))];
            nodes.extend((0..n).map(|_| r#"{"mesh":0}"#.to_string()));
            let json = format!(
                r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],"nodes":[{}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "buffers":[{{"uri":"b.bin","byteLength":36}}],
                "bufferViews":[{{"buffer":0,"byteLength":36}}],
                "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}}]}}"#,
                nodes.join(",")
            );
            let p = write(d.path(), &json, &tri_bin());
            assert!(loader::load(&p).is_err());
        }

        #[test]
        fn truncated_glb_errs() {
            let full = fs::read(fixture("triangle.glb")).unwrap();
            let d = tempfile::tempdir().unwrap();
            for cut in [0, 4, 11, 12, 20, 40, full.len() - 1] {
                let p = d.path().join("t.glb");
                fs::write(&p, &full[..cut]).unwrap();
                assert!(loader::load(&p).is_err(), "cut at {cut} loaded");
            }
        }

        #[test]
        fn garbage_and_empty_files_err() {
            let d = tempfile::tempdir().unwrap();
            for (name, bytes) in [
                ("a.gltf", &b""[..]),
                ("b.gltf", b"{not json"),
                ("c.glb", b"glTF\x02\0\0\0\xff\xff\xff\xff"),
                ("d.gltf", b"{}"),
            ] {
                let p = d.path().join(name);
                fs::write(&p, bytes).unwrap();
                assert!(loader::load(&p).is_err(), "{name} loaded");
            }
        }

        #[test]
        fn remote_and_absolute_buffer_uris_are_refused() {
            let d = tempfile::tempdir().unwrap();
            for uri in ["http://example.com/b.bin", "/etc/passwd"] {
                let json = doc(36, 3, "").replace("b.bin", uri);
                let p = write(d.path(), &json, &tri_bin());
                let err = loader::load(&p).unwrap_err();
                assert!(err.contains("not loaded"), "{uri}: {err}");
            }
        }

        /// `loader::load` on a worker thread; fails instead of hanging the
        /// suite when the load blocks.
        fn load_within(p: &Path, limit: std::time::Duration) -> Result<Mesh, String> {
            let (tx, rx) = std::sync::mpsc::channel();
            let p = p.to_path_buf();
            std::thread::spawn(move || {
                let _ = tx.send(loader::load(&p));
            });
            rx.recv_timeout(limit)
                .unwrap_or_else(|_| panic!("load still running after {limit:?}"))
        }

        #[test]
        fn buffer_paths_leaving_the_files_directory_are_refused() {
            let d = tempfile::tempdir().unwrap();
            let sub = d.path().join("model");
            fs::create_dir(&sub).unwrap();
            fs::write(d.path().join("outside.bin"), tri_bin()).unwrap();
            std::os::unix::fs::symlink(d.path().join("outside.bin"), sub.join("link.bin")).unwrap();
            std::os::unix::fs::symlink("/dev/zero", sub.join("zero.bin")).unwrap();
            for uri in [
                "../outside.bin",
                "sub/../../outside.bin",
                "../../../../../../../../../../../../dev/zero",
                "link.bin",
                "zero.bin",
            ] {
                let json = doc(36, 3, "").replace("b.bin", uri);
                let p = write(&sub, &json, &tri_bin());
                let err = load_within(&p, std::time::Duration::from_secs(5)).unwrap_err();
                assert!(err.contains("not loaded"), "{uri}: {err}");
            }
        }

        #[test]
        fn non_regular_buffer_files_are_refused() {
            let d = tempfile::tempdir().unwrap();
            let fifo = d.path().join("pipe.bin");
            // Made in-process: a child process would be counted by the STEP
            // tests that check this process has no helper left running.
            unsafe extern "C" {
                fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
            }
            let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: `c_path` is a valid NUL-terminated path for the call's duration.
            assert_eq!(
                unsafe { mkfifo(c_path.as_ptr(), 0o600) },
                0,
                "mkfifo failed"
            );
            let json = doc(36, 3, "").replace("b.bin", "pipe.bin");
            let p = write(d.path(), &json, &tri_bin());
            let err = load_within(&p, std::time::Duration::from_secs(5)).unwrap_err();
            assert!(err.contains("not loaded"), "{err}");
        }

        #[test]
        fn buffer_file_is_read_only_up_to_its_declared_length() {
            // The file holds two triangles but declares one; a view onto the
            // second is past the declared buffer.
            let d = tempfile::tempdir().unwrap();
            let mut bin = tri_bin();
            bin.extend(tri_bin());
            let json = doc(36, 3, "").replace(
                r#""bufferViews":[{"buffer":0,"byteLength":36}]"#,
                r#""bufferViews":[{"buffer":0,"byteOffset":36,"byteLength":36}]"#,
            );
            let p = write(d.path(), &json, &bin);
            let err = loader::load(&p).unwrap_err();
            assert!(err.contains("past its buffer"), "{err}");
        }

        /// A .glb whose one mesh has a `verts`-vertex POSITION accessor but
        /// a single indexed triangle, listed `instances` times by the scene.
        fn instancing_bomb(verts: usize, instances: usize) -> Vec<u8> {
            let mut bin = tri_bin();
            bin.resize(12 * verts, 0);
            let pos_len = bin.len();
            for i in [0u32, 1, 2] {
                bin.extend(i.to_le_bytes());
            }
            let nodes = vec!["0"; instances].join(",");
            let mut json = format!(
                r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[{nodes}]}}],"nodes":[{{"mesh":0}}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
                "buffers":[{{"byteLength":{bin_len}}}],
                "bufferViews":[{{"buffer":0,"byteLength":{pos_len}}},{{"buffer":0,"byteOffset":{pos_len},"byteLength":12}}],
                "accessors":[{{"bufferView":0,"componentType":5126,"count":{verts},"type":"VEC3","min":[0,0,0],"max":[1,1,0]}},
                {{"bufferView":1,"componentType":5125,"count":3,"type":"SCALAR"}}]}}"#,
                bin_len = bin.len()
            )
            .into_bytes();
            json.resize(json.len().next_multiple_of(4), b' ');
            let chunk = |kind: &[u8; 4], data: &[u8]| {
                let mut c = (data.len() as u32).to_le_bytes().to_vec();
                c.extend(kind);
                c.extend(data);
                c
            };
            let body = [chunk(b"JSON", &json), chunk(b"BIN\0", &bin)].concat();
            let mut glb = b"glTF".to_vec();
            glb.extend(2u32.to_le_bytes());
            glb.extend((12 + body.len() as u32).to_le_bytes());
            glb.extend(body);
            glb
        }

        #[test]
        fn instancing_a_large_accessor_errs_promptly() {
            let d = tempfile::tempdir().unwrap();
            let sane = d.path().join("sane.glb");
            fs::write(&sane, instancing_bomb(3, 2)).unwrap();
            assert_eq!(loader::load(&sane).unwrap().tris.len(), 2);
            // 200k vertices re-read on each of 200k visits; one triangle each.
            let bomb = d.path().join("bomb.glb");
            fs::write(&bomb, instancing_bomb(200_000, 200_000)).unwrap();
            let started = std::time::Instant::now();
            let err = load_within(&bomb, std::time::Duration::from_secs(10)).unwrap_err();
            assert!(err.contains("too much"), "{err}");
            assert!(
                started.elapsed() < std::time::Duration::from_secs(2),
                "took {:?}",
                started.elapsed()
            );
        }

        #[test]
        fn cancelled_load_stops() {
            let token = crate::viewers::load::CancelToken::default();
            token.cancel();
            let err = loader::load_cancellable(&fixture("scene.gltf"), &token).unwrap_err();
            assert_eq!(err, "cancelled");
        }

        #[test]
        fn oversized_file_errs_without_reading() {
            let d = tempfile::tempdir().unwrap();
            let p = d.path().join("huge.glb");
            fs::File::create(&p)
                .unwrap()
                .set_len(MAX_FILE_BYTES + 1)
                .unwrap();
            assert!(loader::load(&p).unwrap_err().contains("too large"));
        }
    }
}
