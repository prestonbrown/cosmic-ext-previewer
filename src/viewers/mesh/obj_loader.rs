// SPDX-License-Identifier: GPL-3.0-only

//! Wavefront OBJ (.obj): vertex positions and faces. Polygons are fanned
//! into triangles; texture coordinates, normals, materials, groups and
//! everything else are ignored.

use super::loader::{Loaded, MeshLoader};
use super::parse::{MAX_FILE_BYTES, MAX_TRIANGLES, Mesh};
use super::polygon;
use crate::viewers::load::CancelToken;
use std::path::Path;

/// Vertices kept; later `v` lines are ignored.
const MAX_VERTICES: usize = 8_000_000;
/// How often (in lines) parsing looks at the cancel flag.
const CANCEL_STRIDE: usize = 8192;

pub struct ObjLoader;

impl MeshLoader for ObjLoader {
    fn extensions(&self) -> &'static [&'static str] {
        &["obj"]
    }
    /// `application/x-tgif` is what shared-mime-info calls `.obj` where the
    /// package's own `model/obj` glob is not installed.
    fn mimes(&self) -> &'static [&'static str] {
        &["model/obj", "model/x.obj", "application/x-tgif"]
    }
    /// OBJ has no signature.
    fn sniff(&self, _head: &[u8]) -> bool {
        false
    }
    fn always_async(&self) -> bool {
        true
    }
    /// OBJ files carry no axis convention; exporters mostly write Y-up.
    fn z_up(&self) -> bool {
        false
    }
    fn load_cancellable(&self, path: &Path, cancel: &CancelToken) -> Result<Loaded, String> {
        let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if len > MAX_FILE_BYTES {
            return Err(format!("file too large: {len}"));
        }
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        parse(&data, &Limits::default(), cancel)
    }
}

pub struct Limits {
    pub max_tris: usize,
    pub max_verts: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_tris: MAX_TRIANGLES, max_verts: MAX_VERTICES }
    }
}

/// The number at the start of a face corner (`7`, `7/2`, `7//3`, `7/2/3`),
/// as an index into the `count` vertices read so far: positive numbers are
/// 1-based, negative ones count back from the last vertex.
fn corner(token: &[u8], count: usize) -> Option<u32> {
    let end = token.iter().position(|&b| b == b'/').unwrap_or(token.len());
    let n: i64 = std::str::from_utf8(&token[..end]).ok()?.parse().ok()?;
    let at = if n > 0 { n - 1 } else { count as i64 + n };
    u32::try_from(at).ok().filter(|_| n != 0 && at >= 0)
}

fn coordinate(token: Option<&[u8]>) -> f32 {
    token
        .and_then(|t| std::str::from_utf8(t).ok())
        .and_then(|t| t.parse().ok())
        .unwrap_or(f32::NAN)
}

pub fn parse(data: &[u8], limits: &Limits, cancel: &CancelToken) -> Result<Loaded, String> {
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<[[f32; 3]; 3]> = Vec::new();
    let mut corners: Vec<u32> = Vec::new();
    let mut partial = false;
    for (n, line) in data.split(|&b| b == b'\n').enumerate() {
        if n.is_multiple_of(CANCEL_STRIDE) && cancel.is_cancelled() {
            return Err("cancelled".to_string());
        }
        let mut tokens = line.split(|b| b.is_ascii_whitespace()).filter(|t| !t.is_empty());
        match tokens.next() {
            Some(b"v") => {
                if verts.len() >= limits.max_verts {
                    partial = true;
                    continue;
                }
                // An unreadable vertex stays as NaN so later indices still
                // point at the right vertices; faces using it are dropped.
                verts.push([coordinate(tokens.next()), coordinate(tokens.next()), coordinate(tokens.next())]);
            }
            Some(b"f") => {
                corners.clear();
                let mut valid = true;
                for token in tokens {
                    match corner(token, verts.len()) {
                        Some(i) => corners.push(i),
                        None => {
                            valid = false;
                            break;
                        }
                    }
                }
                if valid && !polygon::fan(&corners, &verts, &mut tris, limits.max_tris) {
                    partial = true;
                    break;
                }
            }
            _ => {}
        }
    }
    if tris.is_empty() {
        return Err("no faces in this OBJ".to_string());
    }
    let note = partial.then(|| format!("partial: first {} triangles", tris.len()));
    Ok(Loaded { mesh: Mesh { tris }, note })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Loaded, String> {
        parse(s.as_bytes(), &Limits { max_tris: 1000, max_verts: 1000 }, &CancelToken::default())
    }
    fn tris(s: &str) -> Vec<[[f32; 3]; 3]> {
        p(s).unwrap().mesh.tris
    }

    const CUBE: &str = "# cube\nmtllib cube.mtl\no Cube\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 0 0 1\nv 1 0 1\nv 1 1 1\nv 0 1 1\n\
        usemtl m\ns off\nf 1 4 3 2\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\nf 4 1 5 8\n";

    #[test]
    fn quads_are_triangulated() {
        let t = tris(CUBE);
        assert_eq!(t.len(), 12);
        assert_eq!(t[0], [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]]);
    }

    #[test]
    fn texture_and_normal_forms_use_the_position_index() {
        let s = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nvn 0 0 1\n\
                 f 1/1/1 2/2/1 3/3/1\nf 1//1 2//1 3//1\nf 1/1 2/2 3/3\n";
        assert_eq!(tris(s).len(), 3);
    }

    #[test]
    fn negative_indices_count_back_from_the_vertices_so_far() {
        let s = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf -3 -2 -1\nv 5 5 5\nv 6 5 5\nv 5 6 5\nf -3 -2 -1\n";
        let t = tris(s);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0], [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        assert_eq!(t[1], [[5.0, 5.0, 5.0], [6.0, 5.0, 5.0], [5.0, 6.0, 5.0]]);
    }

    #[test]
    fn polygons_fan_and_extra_vertex_fields_are_ignored() {
        let s = "v 0 0 0 1.0\nv 1 0 0 0.5 0.5 0.5\nv 2 1 0\nv 1 2 0\nv 0 1 0\nf 1 2 3 4 5\n";
        assert_eq!(tris(s).len(), 3);
    }

    #[test]
    fn windows_line_endings_and_odd_spacing_parse() {
        let s = "v 0 0 0\r\nv  1\t0 0\r\nv 0 1 0\r\nf 1 2 3  \r\n";
        assert_eq!(tris(s).len(), 1);
    }

    #[test]
    fn a_bad_face_is_skipped_and_the_rest_kept() {
        let s = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 0 1 2\nf 1 2 9\nf 1 x 3\nf 99999999999999999999 1 2\nf -9 1 2\nf 1 2\nf\nf 1 2 3\n";
        assert_eq!(tris(s).len(), 1);
    }

    #[test]
    fn an_unreadable_vertex_keeps_later_indices_aligned() {
        let s = "v 0 0 0\nv oops\nv 1 0 0\nv 0 1 0\nf 1 3 4\nf 1 2 3\n";
        let mut t = tris(s);
        // The shared entry point drops triangles that use the NaN vertex.
        crate::viewers::mesh::loader::drop_undrawable(&mut t);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0][1], [1.0, 0.0, 0.0]);
    }

    #[test]
    fn no_faces_is_an_error() {
        assert!(p("v 0 0 0\nv 1 0 0\n").is_err());
        assert!(p("").is_err());
        assert!(p("hello world\n").is_err());
    }

    #[test]
    fn the_triangle_cap_gives_a_partial_result_with_a_note() {
        let mut s = String::from("v 0 0 0\nv 1 0 0\nv 0 1 0\n");
        for _ in 0..50 {
            s.push_str("f 1 2 3\n");
        }
        let l = parse(s.as_bytes(), &Limits { max_tris: 10, max_verts: 100 }, &CancelToken::default()).unwrap();
        assert_eq!(l.mesh.tris.len(), 10);
        assert!(l.note.unwrap().contains("partial"));
    }

    #[test]
    fn the_vertex_cap_gives_a_partial_result_with_a_note() {
        let mut s = String::new();
        for i in 0..50 {
            s.push_str(&format!("v {i} 0 0\n"));
        }
        s.push_str("f 1 2 3\nf 1 2 60\nf 48 49 50\n");
        let l = parse(s.as_bytes(), &Limits { max_tris: 100, max_verts: 10 }, &CancelToken::default()).unwrap();
        assert_eq!(l.mesh.tris.len(), 1);
        assert!(l.note.unwrap().contains("partial"));
    }

    #[test]
    fn one_enormous_line_is_survived() {
        let mut s = vec![b'v'; 30 << 20];
        s.extend_from_slice(b"\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
        let l = parse(&s, &Limits { max_tris: 10, max_verts: 10 }, &CancelToken::default()).unwrap();
        assert_eq!(l.mesh.tris.len(), 1);
        let mut f = b"v 0 0 0\nf".to_vec();
        f.extend(std::iter::repeat_n(*b" 1", 5_000_000).flatten());
        f.push(b'\n');
        let r = parse(&f, &Limits { max_tris: 10, max_verts: 10 }, &CancelToken::default());
        assert!(r.is_err() || r.unwrap().mesh.tris.len() <= 10);
    }

    #[test]
    fn a_cancelled_parse_stops() {
        let c = CancelToken::default();
        c.cancel();
        let s = "v 0 0 0\n".repeat(100_000) + "f 1 1 1\n";
        let err = parse(s.as_bytes(), &Limits { max_tris: 10, max_verts: 1_000_000 }, &c).unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
    }

    #[test]
    fn the_obj_file_goes_through_the_shared_entry_point_y_up() {
        use crate::viewers::mesh::loader;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.OBJ");
        std::fs::write(&f, "v 0 0 0\nv 1 0 0\nv 0 0 5\nf 1 2 3\n").unwrap();
        let mesh = loader::load(&f).unwrap();
        // Y-up: the Z coordinate stays Z.
        assert_eq!(mesh.tris[0][2], [0.0, 0.0, 5.0]);
        assert!(loader::claimed_by("model/obj", Path::new("/x/a.bin")).is_some());
        assert!(loader::claimed_by("application/x-tgif", Path::new("/x/a.obj")).is_some());
    }
}
