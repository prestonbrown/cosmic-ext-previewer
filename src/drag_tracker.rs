// SPDX-License-Identifier: GPL-3.0-only

//! Cursor tracking for the mesh viewer's orbit drag.
//!
//! [`MouseArea`](crate::mouse_area::MouseArea) reports an in-flight drag as
//! the marquee rectangle spanned by the drag SOURCE and the current cursor
//! (its `State::drag_rect`: per axis, `min`/`max` of the two points). The
//! source is the cursor position at button press and is BIT-STATIONARY for
//! the entire gesture. Consequences, from those semantics alone:
//!
//! - The rect's four corners are the `{x_min,x_max} × {y_min,y_max}` grid;
//!   exactly one corner equals the source, and the true cursor is the corner
//!   DIAGONALLY OPPOSITE it (each coordinate reflected through the rect
//!   center: `2·x + width - s.x`, `2·y + height - s.y`).
//! - A fixed corner choice (e.g. rect.x/y) is the stationary source in two of
//!   four quadrants, pinning dx/dy at 0; a nearest-previous-estimate choice
//!   without more can pin to its first seed. Instead: the source ALWAYS
//!   survives unchanged between consecutive events, so the corners of the
//!   current rect that also existed (within `EPS`) in the previous rect are
//!   the stationary candidates — the source is among them — and the cursor
//!   estimate is the diagonal opposite of a stationary corner.
//! - Axis-aligned cursor motion makes a second corner stationary as well
//!   (e.g. straight down: `(cursor.x, source.y)`). Both stationary corners'
//!   diagonal opposites AGREE on the moving axis (the only axis producing
//!   deltas) and differ only on the stationary axis, whose true delta is 0 —
//!   so any consistent choice yields correct deltas. Ties are broken by
//!   continuity with the previous estimate, which keeps the choice
//!   consistent; near the source the rect is small, so even a flip is bounded
//!   by the (tiny) rect extents.
//! - Mid-gesture reversal THROUGH the source (extents converging onto the
//!   source, then re-expanding with min/max roles swapped) is handled
//!   naturally: matching is on corner POINTS, not min/max roles, and the
//!   source point survives the swap, so its diagonal opposite tracks the
//!   cursor on both sides of the crossing.
//! - If NO corner is stable between events (impossible for a real gesture,
//!   since the source is bit-stable, but guarded anyway) the event is
//!   suppressed rather than guessed at.
//! - A single rect cannot reveal its diagonal (source and cursor are
//!   indistinguishable), so the first event only stores the rect, the second
//!   only seeds the estimate, and deltas begin with the third event — one
//!   inter-event increment of motion is lost, never a spurious jump.

use cosmic::iced::{Point, Rectangle};

/// Corner-match tolerance. The drag source recurs bit-identically across
/// events, so this only absorbs float noise; sub-pixel keeps genuinely
/// moving corners (>= 1px/event under `drag_rect`'s 1px threshold) excluded.
const EPS: f32 = 0.5;

/// Tracks one drag gesture's rect sequence into cursor deltas.
#[derive(Default)]
pub struct DragTracker {
    prev_rect: Option<Rectangle>,
    estimate: Option<Point>,
}

fn corners(rect: &Rectangle) -> [Point; 4] {
    [
        Point::new(rect.x, rect.y),
        Point::new(rect.x, rect.y + rect.height),
        Point::new(rect.x + rect.width, rect.y),
        Point::new(rect.x + rect.width, rect.y + rect.height),
    ]
}

fn dist(a: Point, b: Point) -> f32 {
    ((a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y)).sqrt()
}

impl DragTracker {
    /// Feed the next drag rectangle of the current gesture; returns the
    /// cursor movement since the previous event, or `None` when this event
    /// must be suppressed (gesture warm-up or unstable geometry).
    pub fn delta(&mut self, rect: &Rectangle) -> Option<(f32, f32)> {
        let estimate = self.prev_rect.and_then(|prev| {
            let prev_corners = corners(&prev);
            let mut best: Option<(Point, f32)> = None;
            for corner in corners(rect) {
                // Only corners that did not move since the previous event
                // can be the drag source; the cursor sits diagonally
                // opposite it. Ties (axis-aligned motion: two stationary
                // corners) break toward continuity with the previous
                // estimate; with no estimate yet, scan order wins — both
                // choices agree on the moving axis, so deltas stay correct.
                if !prev_corners.iter().any(|p| dist(corner, *p) <= EPS) {
                    continue;
                }
                let opposite = Point::new(
                    2.0 * rect.x + rect.width - corner.x,
                    2.0 * rect.y + rect.height - corner.y,
                );
                let score = self.estimate.map_or(0.0, |e| dist(opposite, e));
                if best.is_none_or(|(_, best_score)| score <= best_score) {
                    best = Some((opposite, score));
                }
            }
            best.map(|(p, _)| p)
        });
        let delta = match (self.estimate, estimate) {
            (Some(prev), Some(current)) => Some((current.x - prev.x, current.y - prev.y)),
            _ => None,
        };
        self.prev_rect = Some(*rect);
        self.estimate = estimate;
        delta
    }

    /// Clear all gesture state (drag ended, or the viewer switched away).
    pub fn reset(&mut self) {
        self.prev_rect = None;
        self.estimate = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic::iced::Size;

    const SOURCE: Point = Point::new(100.0, 100.0);

    /// MouseArea's drag_rect semantics: marquee between source and cursor.
    fn marquee(cursor: Point) -> Rectangle {
        Rectangle::new(
            Point::new(SOURCE.x.min(cursor.x), SOURCE.y.min(cursor.y)),
            Size::new((SOURCE.x - cursor.x).abs(), (SOURCE.y - cursor.y).abs()),
        )
    }

    fn line(from: Point, to: Point, steps: usize) -> Vec<Point> {
        (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                Point::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t)
            })
            .collect()
    }

    /// Sum of tracker deltas over the path. Events 1-2 warm the tracker
    /// (prev_rect, then first estimate); deltas start at event 3.
    fn perceived(path: &[Point]) -> (f32, f32) {
        let mut tracker = DragTracker::default();
        let mut total = (0.0, 0.0);
        for p in path {
            if let Some((dx, dy)) = tracker.delta(&marquee(*p)) {
                total.0 += dx;
                total.1 += dy;
            }
        }
        total
    }

    /// Perceived total must match the true cursor travel from sample 2
    /// (index 1: the first event whose estimate exists) within 2px.
    fn assert_tracks(path: &[Point]) {
        assert!(path.len() >= 3, "path too short");
        let (px, py) = perceived(path);
        let last = path[path.len() - 1];
        let (wx, wy) = (last.x - path[1].x, last.y - path[1].y);
        assert!(
            (px - wx).abs() <= 2.0,
            "perceived dx {px}, true dx {wx} (path {path:?})"
        );
        assert!(
            (py - wy).abs() <= 2.0,
            "perceived dy {py}, true dy {wy} (path {path:?})"
        );
    }

    #[test]
    fn tracks_right_down_drag() {
        assert_tracks(&line(Point::new(101.0, 101.0), Point::new(130.0, 130.0), 8));
    }

    #[test]
    fn tracks_left_up_drag() {
        assert_tracks(&line(Point::new(99.0, 99.0), Point::new(70.0, 70.0), 8));
    }

    #[test]
    fn tracks_right_up_drag() {
        assert_tracks(&line(Point::new(101.0, 99.0), Point::new(130.0, 70.0), 8));
    }

    #[test]
    fn tracks_left_down_drag() {
        assert_tracks(&line(Point::new(99.0, 101.0), Point::new(70.0, 130.0), 8));
    }

    #[test]
    fn tracks_vertical_drag_with_axis_ambiguity() {
        // Straight down: two corners stationary; dx must stay ~0 while dy
        // tracks fully (the axis-ambiguity only affects the non-moving axis).
        assert_tracks(&line(Point::new(100.0, 101.0), Point::new(100.0, 160.0), 8));
    }

    #[test]
    fn tracks_horizontal_drag_with_axis_ambiguity() {
        assert_tracks(&line(Point::new(101.0, 100.0), Point::new(160.0, 100.0), 8));
    }

    #[test]
    fn tracks_reversal_through_source_quadrant_crossing() {
        // Right-down past the source's diagonal, then reverse THROUGH the
        // source into the opposite quadrant: extents converge onto the
        // source, then re-expand with min/max roles swapped.
        let mut path = line(Point::new(101.0, 101.0), Point::new(140.0, 140.0), 8);
        path.extend(line(Point::new(140.0, 140.0), Point::new(60.0, 60.0), 16)[1..].to_vec());
        assert_tracks(&path);
    }

    #[test]
    fn tracks_reversal_crossing_one_axis_only() {
        // Right-down, then straight up crossing y == source.y into right-up.
        let mut path = line(Point::new(101.0, 101.0), Point::new(120.0, 120.0), 6);
        path.extend(line(Point::new(120.0, 120.0), Point::new(120.0, 70.0), 10)[1..].to_vec());
        assert_tracks(&path);
    }

    #[test]
    fn zero_net_motion_drag_reports_zero_total() {
        // Out and back to the starting offset: the only net rotation is the
        // warm-up's lost first step (deltas are measured from sample 2).
        let mut path = line(Point::new(101.0, 101.0), Point::new(125.0, 118.0), 8);
        path.extend(line(Point::new(125.0, 118.0), Point::new(101.0, 101.0), 8)[1..].to_vec());
        let (px, py) = perceived(&path);
        let last = path[path.len() - 1];
        let (wx, wy) = (last.x - path[1].x, last.y - path[1].y);
        assert!((px - wx).abs() <= 2.0, "net dx {px} vs {wx}");
        assert!((py - wy).abs() <= 2.0, "net dy {py} vs {wy}");
    }

    #[test]
    fn suppresses_when_no_corner_stable() {
        let mut tracker = DragTracker::default();
        assert_eq!(tracker.delta(&marquee(Point::new(130.0, 130.0))), None);
        assert_eq!(tracker.delta(&marquee(Point::new(131.0, 131.0))), None);
        // Teleport: rect shares no corner with the previous one — suppressed.
        let far = Rectangle::new(Point::new(500.0, 500.0), Size::new(40.0, 40.0));
        assert_eq!(tracker.delta(&far), None);
        // Recovery takes two events (re-seed, then first delta).
        assert_eq!(
            tracker.delta(&Rectangle::new(
                Point::new(500.0, 500.0),
                Size::new(41.0, 41.0)
            )),
            None
        );
        assert_eq!(
            tracker.delta(&Rectangle::new(
                Point::new(500.0, 500.0),
                Size::new(42.0, 42.0)
            )),
            Some((1.0, 1.0))
        );
    }

    #[test]
    fn reset_forgets_previous_gesture() {
        let mut tracker = DragTracker::default();
        tracker.delta(&marquee(Point::new(130.0, 130.0)));
        tracker.delta(&marquee(Point::new(135.0, 135.0)));
        tracker.reset();
        // A fresh gesture's first event warms up again instead of comparing
        // against the stale rect.
        assert_eq!(tracker.delta(&marquee(Point::new(103.0, 103.0))), None);
    }
}
