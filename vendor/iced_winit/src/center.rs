//! Keeping a window centered on its screen as the program resizes it, on
//! backends that let a client place its window (X11): centered on the work
//! area until the user moves the window, then about the user's spot.

use std::collections::HashMap;
use std::sync::Mutex;

use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::window::WindowId;

/// A window the program placed may be reported this far off where it was
/// put (rounding, a window manager's frame); further off, the user moved it.
const MOVE_SLACK: i32 = 4;

/// A rectangle of the screen, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub at: PhysicalPosition<i32>,
    pub size: PhysicalSize<u32>,
}

impl Area {
    fn center(self) -> PhysicalPosition<i32> {
        PhysicalPosition::new(
            self.at.x + (self.size.width / 2) as i32,
            self.at.y + (self.size.height / 2) as i32,
        )
    }

    /// The part of `self` inside `other`, or `self` when they do not meet.
    pub fn within(self, other: Area) -> Area {
        let axis = |a: i32, a_len: u32, b: i32, b_len: u32| {
            let start = a.max(b);
            let end = (i64::from(a) + i64::from(a_len)).min(i64::from(b) + i64::from(b_len));
            (start, end - i64::from(start))
        };
        let (x, w) = axis(self.at.x, self.size.width, other.at.x, other.size.width);
        let (y, h) = axis(self.at.y, self.size.height, other.at.y, other.size.height);
        if w <= 0 || h <= 0 {
            return self;
        }
        Area {
            at: PhysicalPosition::new(x, y),
            size: PhysicalSize::new(w as u32, h as u32),
        }
    }
}

/// Where one window is kept centered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Centering {
    /// The center the user chose by moving the window.
    user_center: Option<PhysicalPosition<i32>>,
    /// Where the program last put the window.
    placed_at: Option<PhysicalPosition<i32>>,
}

impl Centering {
    /// Where a window now at `position`, `outer` in size, goes when it
    /// becomes `new_outer` in size on `area`: centered on the area, or on
    /// the user's spot once the user has moved it, and kept on the area
    /// (its top-left corner on it when it is larger). Keeping it on the area
    /// does not move the center it is kept about.
    pub fn place(
        &mut self,
        position: PhysicalPosition<i32>,
        outer: PhysicalSize<u32>,
        new_outer: PhysicalSize<u32>,
        area: Area,
    ) -> PhysicalPosition<i32> {
        if let Some(placed) = self.placed_at
            && ((position.x - placed.x).abs() > MOVE_SLACK
                || (position.y - placed.y).abs() > MOVE_SLACK)
        {
            self.user_center = Some(PhysicalPosition::new(
                position.x + (outer.width / 2) as i32,
                position.y + (outer.height / 2) as i32,
            ));
        }
        let center = self.user_center.unwrap_or(area.center());
        let axis = |center: i32, len: u32, at: i32, area_len: u32| {
            let wanted = i64::from(center) - i64::from(len / 2);
            let last = i64::from(at) + i64::from(area_len) - i64::from(len);
            let placed = wanted.min(last).max(i64::from(at));
            placed.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        };
        let placed = PhysicalPosition::new(
            axis(center.x, new_outer.width, area.at.x, area.size.width),
            axis(center.y, new_outer.height, area.at.y, area.size.height),
        );
        self.placed_at = Some(placed);
        placed
    }
}

static CENTERING: Mutex<Option<HashMap<WindowId, Centering>>> = Mutex::new(None);

/// [`Centering::place`] for the window `id`, remembering its state.
pub fn place(
    id: WindowId,
    position: PhysicalPosition<i32>,
    outer: PhysicalSize<u32>,
    new_outer: PhysicalSize<u32>,
    area: Area,
) -> PhysicalPosition<i32> {
    let mut windows = CENTERING.lock().unwrap_or_else(|e| e.into_inner());
    windows
        .get_or_insert_with(HashMap::new)
        .entry(id)
        .or_default()
        .place(position, outer, new_outer, area)
}

/// The part of `window`'s monitor to center it on: the work area there,
/// else the whole monitor. `None` on a backend with no window positions
/// (Wayland) or when the monitor is unknown.
pub fn area(window: &dyn winit::window::Window) -> Option<Area> {
    window.outer_position().ok()?;
    let monitor = window.current_monitor()?;
    let screen = Area {
        at: monitor.position()?,
        size: monitor.current_video_mode()?.size(),
    };
    Some(work_area().map_or(screen, |work| screen.within(work)))
}

/// Centers a window just created, before it is shown, on its monitor.
pub fn opened(window: &dyn winit::window::Window) {
    if let Some(area) = area(window) {
        let outer = window.outer_size();
        let position = place(window.id(), PhysicalPosition::new(0, 0), outer, outer, area);
        window.set_outer_position(position.into());
    }
}

/// The window manager's work area (`_NET_WORKAREA` for the current
/// desktop): the screen less panels and docks. `None` without a window
/// manager that sets it.
#[cfg(all(
    unix,
    not(any(
        target_os = "redox",
        target_family = "wasm",
        target_os = "android",
        target_vendor = "apple"
    ))
))]
pub fn work_area() -> Option<Area> {
    use std::sync::OnceLock;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    use x11rb::rust_connection::RustConnection;

    static X: OnceLock<Option<(RustConnection, usize)>> = OnceLock::new();
    let (conn, screen) = X.get_or_init(|| x11rb::connect(None).ok()).as_ref()?;
    let root = conn.setup().roots.get(*screen)?.root;
    let atom = |name: &[u8]| Some(conn.intern_atom(true, name).ok()?.reply().ok()?.atom);
    let cardinals = |name: &[u8], long_len: u32| -> Option<Vec<u32>> {
        let property = conn
            .get_property(false, root, atom(name)?, AtomEnum::CARDINAL, 0, long_len)
            .ok()?
            .reply()
            .ok()?;
        Some(property.value32()?.collect())
    };
    let desktop = cardinals(b"_NET_CURRENT_DESKTOP", 1)
        .and_then(|d| d.first().copied())
        .unwrap_or(0) as usize;
    let areas = cardinals(b"_NET_WORKAREA", 4 * 64)?;
    let area = areas
        .chunks_exact(4)
        .nth(desktop)
        .or(areas.chunks_exact(4).next())?;
    (area[2] > 0 && area[3] > 0).then(|| Area {
        at: PhysicalPosition::new(area[0] as i32, area[1] as i32),
        size: PhysicalSize::new(area[2], area[3]),
    })
}

#[cfg(not(all(
    unix,
    not(any(
        target_os = "redox",
        target_family = "wasm",
        target_os = "android",
        target_vendor = "apple"
    ))
)))]
pub fn work_area() -> Option<Area> {
    None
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

    fn area(x: i32, y: i32, w: u32, h: u32) -> Area {
        Area {
            at: at(x, y),
            size: size(w, h),
        }
    }

    const SCREEN: Area = Area {
        at: PhysicalPosition::new(0, 0),
        size: PhysicalSize::new(1600, 1000),
    };

    fn center_of(p: PhysicalPosition<i32>, s: PhysicalSize<u32>) -> PhysicalPosition<i32> {
        at(p.x + (s.width / 2) as i32, p.y + (s.height / 2) as i32)
    }

    #[test]
    fn each_size_is_centered_on_the_screen() {
        // The window opened at 0,0 (no window manager places it).
        let mut c = Centering::default();
        let mut position = at(0, 0);
        let mut outer = size(1440, 399);
        for next in [
            size(360, 900),
            size(360, 180),
            size(856, 750),
            size(1440, 399),
        ] {
            position = c.place(position, outer, next, SCREEN);
            outer = next;
            assert_eq!(center_of(position, outer), at(800, 500), "{next:?}");
        }
    }

    #[test]
    fn keeping_a_tall_window_on_the_screen_does_not_move_the_center() {
        let mut c = Centering::default();
        let p = c.place(at(620, 410), size(360, 180), size(400, 1100), SCREEN);
        assert_eq!(p, at(600, 0));
        let p = c.place(p, size(400, 1100), size(360, 180), SCREEN);
        assert_eq!(center_of(p, size(360, 180)), at(800, 500));
    }

    #[test]
    fn a_window_the_user_moved_stays_about_the_users_spot() {
        let mut c = Centering::default();
        let p = c.place(at(0, 0), size(400, 200), size(1000, 600), SCREEN);
        assert_eq!(p, at(300, 200));
        // The user drags it so that its center is at (500, 400).
        let p = c.place(at(0, 100), size(1000, 600), size(360, 180), SCREEN);
        assert_eq!(center_of(p, size(360, 180)), at(500, 400));
        // Kept on the screen when it grows, about the same spot after.
        let p = c.place(p, size(360, 180), size(1200, 900), SCREEN);
        assert_eq!(p, at(0, 0));
        let p = c.place(p, size(1200, 900), size(400, 200), SCREEN);
        assert_eq!(center_of(p, size(400, 200)), at(500, 400));
    }

    #[test]
    fn a_window_reported_a_pixel_off_was_not_moved_by_the_user() {
        let mut c = Centering::default();
        let p = c.place(at(0, 0), size(400, 200), size(1000, 600), SCREEN);
        let p = c.place(
            at(p.x + 1, p.y - 2),
            size(1000, 600),
            size(360, 180),
            SCREEN,
        );
        assert_eq!(center_of(p, size(360, 180)), at(800, 500));
    }

    #[test]
    fn the_work_area_is_centered_on_not_the_screen() {
        // A 50 px panel along the top.
        let work = area(0, 50, 1600, 950);
        let mut c = Centering::default();
        let p = c.place(at(0, 0), size(400, 200), size(1000, 600), work);
        assert_eq!(p, at(300, 225));
        assert_eq!(work.within(SCREEN), work);
    }

    #[test]
    fn a_second_monitors_work_area_is_its_own_part_of_the_desktop() {
        // _NET_WORKAREA spans both monitors; the right-hand one starts at 1600.
        let desktop = area(0, 30, 3200, 970);
        let right = area(1600, 0, 1600, 1000);
        assert_eq!(right.within(desktop), area(1600, 30, 1600, 970));
        // A work area that misses the monitor leaves the monitor.
        assert_eq!(right.within(area(0, 0, 1600, 1000)), right);
    }
}
