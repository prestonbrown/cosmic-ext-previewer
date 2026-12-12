// SPDX-License-Identifier: GPL-3.0-only

//! Polygon faces to triangles, shared by the loaders whose files store
//! faces with any number of corners (OBJ, PLY).

/// Appends the fan `p0 p1 p2`, `p0 p2 p3`, ... of the polygon `corners` (indices
/// into `verts`) to `tris`, stopping once `tris` holds `max` triangles.
/// Returns `false` when it stopped for that reason. A polygon with an index
/// outside `verts` adds nothing.
pub fn fan(corners: &[u32], verts: &[[f32; 3]], tris: &mut Vec<[[f32; 3]; 3]>, max: usize) -> bool {
    let Some(pts) = corners
        .iter()
        .map(|&i| verts.get(i as usize).copied())
        .collect::<Option<Vec<_>>>()
    else {
        return true;
    };
    for k in 1..pts.len().saturating_sub(1) {
        if tris.len() >= max {
            return false;
        }
        tris.push([pts[0], pts[k], pts[k + 1]]);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: [[f32; 3]; 5] = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.5, 2.0, 0.0],
    ];

    #[test]
    fn a_polygon_becomes_a_fan_around_its_first_corner() {
        let mut t = Vec::new();
        assert!(fan(&[0, 1, 2, 3, 4], &V, &mut t, 100));
        assert_eq!(t.len(), 3);
        assert_eq!(t[0], [V[0], V[1], V[2]]);
        assert_eq!(t[2], [V[0], V[3], V[4]]);
    }

    #[test]
    fn degenerate_and_invalid_polygons_add_nothing() {
        let mut t = Vec::new();
        assert!(fan(&[0, 1], &V, &mut t, 100));
        assert!(fan(&[], &V, &mut t, 100));
        assert!(fan(&[0, 1, 9], &V, &mut t, 100));
        assert!(t.is_empty());
    }

    #[test]
    fn the_cap_stops_a_polygon_midway() {
        let mut t = Vec::new();
        assert!(!fan(&[0, 1, 2, 3, 4], &V, &mut t, 2));
        assert_eq!(t.len(), 2);
    }
}
