// SPDX-License-Identifier: GPL-3.0-only

//! Per-corner shading normals: each corner of each triangle gets the
//! average of the face normals around its vertex that bend from its own
//! face by less than the crease angle. Curved surfaces then shade smoothly
//! across their facets while hard edges stay sharp.

use super::parse::Mesh;

/// Faces meeting at more than this angle keep a hard edge between them.
pub const CREASE_DEG: f32 = 35.0;

/// A vertex shared by more faces than this shades flat: the pairwise crease
/// test is quadratic in the fan size, and such fans (a cone's apex, the
/// center of a disc) are planar or degenerate anyway.
const MAX_FAN: usize = 256;

/// A unit normal stored in 3 bytes: each component times 127.
pub type PackedNormal = [i8; 3];

pub fn pack(n: [f32; 3]) -> PackedNormal {
    // NaN casts to 0, so hostile coordinates give a zero normal, not a panic.
    n.map(|c| (c * 127.0).round().clamp(-127.0, 127.0) as i8)
}

/// The unit normal `n` was packed from, to within about half a degree.
pub fn unpack(n: PackedNormal) -> [f32; 3] {
    normalize_or(n.map(f32::from), [0.0; 3])
}

/// Three shading normals per triangle of `mesh`, in its own space.
/// Vertices are matched by exact position, as indexed formats and STL
/// writers both repeat them bit for bit.
pub fn smooth_normals(mesh: &Mesh, crease_deg: f32) -> Vec<[PackedNormal; 3]> {
    let cos_crease = crease_deg.to_radians().cos();
    let faces: Vec<[f32; 3]> = mesh.tris.iter().map(|t| face_normal(*t)).collect();
    // Corners sorted by position put every vertex's fan in one run.
    let mut corners: Vec<([u32; 3], u32)> = mesh
        .tris
        .iter()
        .enumerate()
        .flat_map(|(i, t)| (0..3).map(move |c| (t[c].map(f32::to_bits), (i * 3 + c) as u32)))
        .collect();
    corners.sort_unstable_by_key(|&(key, _)| key);
    let mut out: Vec<[PackedNormal; 3]> = faces.iter().map(|&n| [pack(n); 3]).collect();
    // Each corner's face normal and angle, per fan: reused by every other
    // corner of the fan.
    let mut members: Vec<([f32; 3], f32)> = Vec::with_capacity(MAX_FAN);
    for fan in corners.chunk_by(|a, b| a.0 == b.0) {
        if fan.len() < 2 || fan.len() > MAX_FAN {
            continue;
        }
        members.clear();
        members.extend(fan.iter().map(|&(_, corner)| {
            let (tri, at) = (corner as usize / 3, corner as usize % 3);
            (faces[tri], corner_angle(mesh.tris[tri], at))
        }));
        for (&(_, corner), &(own, _)) in fan.iter().zip(&members) {
            let mut sum = [0.0f32; 3];
            for &(n, w) in &members {
                if dot(own, n) >= cos_crease {
                    sum = [0, 1, 2].map(|k| sum[k] + n[k] * w);
                }
            }
            out[corner as usize / 3][corner as usize % 3] = pack(normalize_or(sum, own));
        }
    }
    out
}

/// The triangle's unit normal; zero for a degenerate triangle.
fn face_normal(t: [[f32; 3]; 3]) -> [f32; 3] {
    let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
    normalize_or(n, [0.0; 3])
}

/// The triangle's interior angle at corner `at`, in radians: a corner's
/// share of a vertex's normal, so a fan of slivers does not outvote one
/// wide face.
fn corner_angle(t: [[f32; 3]; 3], at: usize) -> f32 {
    let (a, b) = (sub(t[(at + 1) % 3], t[at]), sub(t[(at + 2) % 3], t[at]));
    let len = (dot(a, a) * dot(b, b)).sqrt();
    if len > 0.0 {
        (dot(a, b) / len).clamp(-1.0, 1.0).acos()
    } else {
        0.0
    }
}

fn normalize_or(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len = dot(v, v).sqrt();
    if len > 1e-12 {
        v.map(|c| c / len)
    } else {
        fallback
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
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

    /// Two triangles sharing the edge (0,0,0)-(0,1,0): one in the z = 0
    /// plane, the other tilted up out of it by `fold_deg`.
    fn folded(fold_deg: f32) -> Mesh {
        let (s, c) = fold_deg.to_radians().sin_cos();
        Mesh {
            tris: vec![
                [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]],
                [[0.0, 1.0, 0.0], [0.0, 0.0, 0.0], [c, 0.0, s]],
            ],
        }
    }

    fn angle_deg(a: [f32; 3], b: [f32; 3]) -> f32 {
        dot(a, b).clamp(-1.0, 1.0).acos().to_degrees()
    }

    #[test]
    fn a_shallow_fold_shades_smoothly_across_its_shared_edge() {
        let mesh = folded(20.0);
        let n = smooth_normals(&mesh, CREASE_DEG);
        // The shared corners of both faces get one normal, halfway between.
        let (a, b) = (unpack(n[0][0]), unpack(n[1][1]));
        assert!(angle_deg(a, b) < 2.0, "{a:?} vs {b:?}");
        let own = face_normal(mesh.tris[0]);
        let bend = angle_deg(a, own);
        assert!((7.0..13.0).contains(&bend), "bent {bend} deg from its face");
        // The corner off the shared edge keeps its face's own normal.
        assert!(angle_deg(unpack(n[0][2]), own) < 1.0);
    }

    #[test]
    fn a_sharp_crease_keeps_each_face_flat() {
        let mesh = folded(60.0);
        let n = smooth_normals(&mesh, CREASE_DEG);
        for (t, corners) in n.iter().enumerate() {
            let own = face_normal(mesh.tris[t]);
            for c in corners {
                let off = angle_deg(unpack(*c), own);
                assert!(
                    off < 1.0,
                    "triangle {t} corner bent {off} deg: {c:?} vs {own:?}"
                );
            }
        }
    }

    #[test]
    fn hostile_and_degenerate_triangles_do_not_panic() {
        let mesh = Mesh {
            tris: vec![
                [[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                [[0.0; 3]; 3],
                [[f32::INFINITY, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            ],
        };
        assert_eq!(smooth_normals(&mesh, CREASE_DEG).len(), 3);
    }
}
