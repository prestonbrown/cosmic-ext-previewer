//! Keeping a window's centre where it was when the program resizes it, on
//! backends that let a client place its window (X11).

use winit::dpi::{PhysicalPosition, PhysicalSize};

/// Where a window at `position`, `outer` in size, goes when it becomes
/// `new_outer` in size: its centre stays put, and it stays on the monitor
/// at `monitor_at`, `monitor` in size (its top-left corner on screen when it
/// is larger than the monitor).
pub fn kept_centred(
    position: PhysicalPosition<i32>,
    outer: PhysicalSize<u32>,
    new_outer: PhysicalSize<u32>,
    monitor_at: PhysicalPosition<i32>,
    monitor: PhysicalSize<u32>,
) -> PhysicalPosition<i32> {
    let axis = |at: i32, len: u32, new_len: u32, mon_at: i32, mon_len: u32| {
        let centre = i64::from(at) + i64::from(len) / 2;
        let wanted = centre - i64::from(new_len) / 2;
        let last = i64::from(mon_at) + i64::from(mon_len) - i64::from(new_len);
        let placed = wanted.min(last).max(i64::from(mon_at));
        placed.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    };
    PhysicalPosition::new(
        axis(
            position.x,
            outer.width,
            new_outer.width,
            monitor_at.x,
            monitor.width,
        ),
        axis(
            position.y,
            outer.height,
            new_outer.height,
            monitor_at.y,
            monitor.height,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i32, y: i32) -> PhysicalPosition<i32> {
        PhysicalPosition::new(x, y)
    }

    fn size(w: u32, h: u32) -> PhysicalSize<u32> {
        PhysicalSize::new(w, h)
    }

    const HD: PhysicalSize<u32> = PhysicalSize::new(1920, 1080);

    #[test]
    fn growing_and_shrinking_keep_the_centre() {
        // Centred on a 1920x1080 monitor: centre (960, 540).
        let grown = kept_centred(at(760, 440), size(400, 200), size(1000, 600), at(0, 0), HD);
        assert_eq!(grown, at(460, 240));
        let shrunk = kept_centred(grown, size(1000, 600), size(360, 180), at(0, 0), HD);
        assert_eq!(shrunk, at(780, 450));
    }

    #[test]
    fn a_window_near_an_edge_is_kept_on_the_monitor() {
        // Near the bottom-right corner, growing would run off it.
        let p = kept_centred(at(1500, 800), size(360, 180), size(1000, 700), at(0, 0), HD);
        assert_eq!(p, at(920, 380));
        // Near the top-left corner.
        let p = kept_centred(at(10, 10), size(360, 180), size(1000, 700), at(0, 0), HD);
        assert_eq!(p, at(0, 0));
    }

    #[test]
    fn the_window_stays_on_its_own_monitor() {
        // The right-hand monitor of two, starting at x = 1920.
        let p = kept_centred(
            at(1930, 100),
            size(360, 180),
            size(1000, 700),
            at(1920, 0),
            HD,
        );
        assert_eq!(p, at(1920, 0));
        let p = kept_centred(
            at(3500, 900),
            size(360, 180),
            size(1000, 700),
            at(1920, 0),
            HD,
        );
        assert_eq!(p, at(2840, 380));
    }

    #[test]
    fn a_window_larger_than_the_monitor_keeps_its_top_left_on_it() {
        let p = kept_centred(at(700, 400), size(400, 200), size(2400, 1200), at(0, 0), HD);
        assert_eq!(p, at(0, 0));
    }
}
