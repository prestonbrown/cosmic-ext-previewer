// SPDX-License-Identifier: GPL-3.0-only

pub const DEFAULT_DIST: f32 = 4.0;
pub const MAX_DIST: f32 = 20.0;
/// Focal length for the 45 degree vertical field of view (1 / tan(22.5 deg)).
pub const FOCAL: f32 = 2.414_213_6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    /// The point the camera orbits and looks at.
    pub target: [f32; 3],
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            // A three-quarter view: a model that is long along the view axis
            // is not foreshortened to a dot.
            yaw: 0.6,
            pitch: 0.35,
            dist: DEFAULT_DIST,
            target: [0.0; 3],
        }
    }
}

impl Camera {
    pub fn rotate(&mut self, dx: f32, dy: f32) {
        self.yaw += dx * 0.01;
        self.pitch = (self.pitch + dy * 0.01).clamp(-1.45, 1.45);
    }

    pub fn dolly(&mut self, factor: f32) {
        self.dist = (self.dist * factor).clamp(1.5, MAX_DIST);
    }

    /// Rotate a world point into the view's axes (x right, y up, z toward
    /// the camera), ignoring distance and perspective.
    pub fn to_view_axes(&self, p: [f32; 3]) -> [f32; 3] {
        let (sin_y, cos_y) = self.yaw.sin_cos();
        let (sin_p, cos_p) = self.pitch.sin_cos();
        let x1 = p[0] * cos_y + p[2] * sin_y;
        let z1 = -p[0] * sin_y + p[2] * cos_y;
        [x1, p[1] * cos_p - z1 * sin_p, p[1] * sin_p + z1 * cos_p]
    }

    /// Inverse of `to_view_axes`.
    pub fn from_view_axes(&self, v: [f32; 3]) -> [f32; 3] {
        let (sin_y, cos_y) = self.yaw.sin_cos();
        let (sin_p, cos_p) = self.pitch.sin_cos();
        let y1 = v[1] * cos_p + v[2] * sin_p;
        let z1 = -v[1] * sin_p + v[2] * cos_p;
        [v[0] * cos_y - z1 * sin_y, y1, v[0] * sin_y + z1 * cos_y]
    }

    /// Perspective projection; returns (screen_x, screen_y, camera_z).
    /// None when the vertex is behind the near plane.
    pub fn project(&self, p: [f32; 3], viewport: (f32, f32)) -> Option<(f32, f32, f32)> {
        let p = [
            p[0] - self.target[0],
            p[1] - self.target[1],
            p[2] - self.target[2],
        ];
        let (sin_y, cos_y) = self.yaw.sin_cos();
        // Ry(yaw)
        let x1 = p[0] * cos_y + p[2] * sin_y;
        let z1 = -p[0] * sin_y + p[2] * cos_y;
        let y1 = p[1];
        // Rx(pitch)
        let (sin_p, cos_p) = self.pitch.sin_cos();
        let y2 = y1 * cos_p - z1 * sin_p;
        let z2 = y1 * sin_p + z1 * cos_p;
        // camera at (0, 0, dist) looking at origin
        let zc = z2 - self.dist;
        if zc >= -0.1 {
            return None; // behind / too close to near plane
        }
        let f = FOCAL; // fov 45°
        let (w, h) = viewport;
        // The field of view spans the short side, so a window of any shape
        // shows the model undistorted.
        let half = 0.5 * w.min(h) * f / -zc;
        Some((w * 0.5 + x1 * half, h * 0.5 - y2 * half, zc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_projects_to_screen_center_for_default_camera() {
        let cam = Camera::default();
        let (x, y, _) = cam.project([0.0, 0.0, 0.0], (480.0, 600.0)).unwrap();
        assert!((x - 240.0).abs() < 1e-3, "x was {x}");
        assert!((y - 300.0).abs() < 1.0, "y was {y}"); // small pitch tilts center slightly
    }

    #[test]
    fn point_toward_camera_has_larger_screen_x_than_point_away() {
        let cam = Camera {
            yaw: 0.0,
            pitch: 0.0,
            ..Default::default()
        }; // look straight down -z
        let (x_front, _, zf) = cam.project([1.0, 0.0, 0.0], (480.0, 600.0)).unwrap();
        let (x_back, _, zb) = cam.project([-1.0, 0.0, 0.0], (480.0, 600.0)).unwrap();
        assert!(x_front > x_back);
        assert_eq!(zf, zb); // mirror points across the view axis share depth
    }

    #[test]
    fn equal_world_distances_project_to_equal_pixel_distances_in_any_window_shape() {
        let cam = Camera {
            yaw: 0.0,
            pitch: 0.0,
            ..Default::default()
        };
        for vp in [(400.0, 200.0), (200.0, 400.0), (300.0, 300.0)] {
            let (cx, cy, _) = cam.project([0.0, 0.0, 0.0], vp).unwrap();
            let (x, _, _) = cam.project([1.0, 0.0, 0.0], vp).unwrap();
            let (_, y, _) = cam.project([0.0, 1.0, 0.0], vp).unwrap();
            assert!(
                ((x - cx) - (cy - y)).abs() < 1e-3,
                "{vp:?}: dx {} dy {}",
                x - cx,
                cy - y
            );
            assert_eq!(cx, vp.0 / 2.0);
        }
    }

    #[test]
    fn behind_camera_is_none() {
        // camera exactly at (0, 0, dist) looking at origin
        let cam = Camera {
            yaw: 0.0,
            pitch: 0.0,
            dist: 4.0,
            ..Default::default()
        };
        // point at the camera position is at zc ~ 0 → None
        assert!(cam.project([0.0, 0.0, 3.95], (480.0, 600.0)).is_none());
        assert!(cam.project([0.0, 0.0, 4.5], (480.0, 600.0)).is_none()); // behind the camera
        assert!(cam.project([0.0, 0.0, 0.0], (480.0, 600.0)).is_some()); // origin itself is visible
    }

    #[test]
    fn rotate_and_dolly_clamp() {
        let mut cam = Camera::default();
        cam.rotate(100.0, -200.0); // huge dy drives pitch past the clamp
        assert!((cam.pitch - (-1.45)).abs() < 1e-6);
        cam.dolly(0.001);
        assert!((cam.dist - 1.5).abs() < 1e-6);
        cam.dolly(1000.0);
        assert!((cam.dist - 20.0).abs() < 1e-6);
    }
}
