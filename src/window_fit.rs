// SPDX-License-Identifier: GPL-3.0-only

//! The window's size for the file on show. Each viewer reports what its
//! content is, as a [`ContentSize`]; [`fitted_window`] alone turns that into
//! a window size for the monitor, so every kind obeys the same caps and
//! minimums. Sizes are logical units (iced's, which include the app's own
//! scale) unless a name says pixels.

use cosmic::iced::Size;
use std::time::{Duration, Instant};

/// Share of the monitor's width and height the window may cover.
pub const CAP: f32 = 0.9;
/// The size a window is created at, before a file sizes it.
pub const OPENING_WINDOW: Size = Size::new(480.0, 600.0);
/// The smallest window; the window settings carry the same minimum.
pub const MIN_WINDOW: Size = Size::new(360.0, 180.0);
/// The largest window, set so that the window has a maximum: without one,
/// cosmic-comp shrinks a new floating window wider or taller than two
/// thirds of the screen, and that shrink reads as the layout's size. The
/// window settings carry the same maximum.
pub const MAX_WINDOW: Size = LARGEST_MONITOR;
/// Assumed when the monitor's size is not known (yet).
pub const FALLBACK_MONITOR: Size = Size::new(1280.0, 800.0);
/// A monitor reported smaller than this counts as this size: smaller is a
/// broken report, not a screen.
pub const SMALLEST_MONITOR: Size = Size::new(640.0, 480.0);
/// A monitor reported larger than this is a broken report.
pub const LARGEST_MONITOR: Size = Size::new(32768.0, 32768.0);
/// A page's window is this share of the monitor's height.
pub const PAGE_HEIGHT: f32 = 0.85;
/// A text or table window is at most this share of the monitor's height.
pub const TEXT_HEIGHT: f32 = 0.75;
/// A short text file's window is at least this tall.
pub const TEXT_MIN_HEIGHT: f32 = 240.0;
/// Columns a text or code window is wide.
pub const TEXT_COLUMNS: u32 = 100;
/// Columns a rendered Markdown window is wide.
pub const MARKDOWN_COLUMNS: u32 = 80;
/// A 3D model's window is this share of the monitor's height, at 4:3.
pub const MODEL_HEIGHT: f32 = 0.6;
/// Font specimens, archive listings and info cards.
pub const CARD: Size = Size::new(640.0, 560.0);
/// Letter, portrait: a document page before its real shape is known.
pub const LETTER_ASPECT: f32 = 8.5 / 11.0;
/// A slide before its real shape is known.
pub const SLIDE_ASPECT: f32 = 16.0 / 9.0;

/// What a viewer shows, as far as the window's size goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContentSize {
    /// Raster pixels (an image, a video frame, a slicer's picture): shown
    /// one to one when they fit, at the display's scale.
    Pixels { width: u32, height: u32 },
    /// A drawing's own size in logical units (an SVG's user units).
    Logical(Size),
    /// A page of this width-to-height ratio.
    Page { aspect: f32 },
    /// Text `columns` wide and `lines` tall, in the font's measured metrics.
    Text {
        columns: u32,
        lines: u32,
        metrics: TextMetrics,
    },
    /// A table at its laid-out size.
    Table(Size),
    /// A 3D model, which has no shape of its own.
    Model,
    /// A font specimen, archive listing or info card.
    Card,
}

/// One column's advance and one line's height of a font, measured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub advance: f32,
    pub line_height: f32,
}

/// Space the window spends around the content: the header bar, a footer
/// strip, padding.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Chrome {
    pub width: f32,
    pub height: f32,
}

/// The screen the window is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    /// The monitor's logical size; `None` when it is not known.
    pub monitor: Option<Size>,
    /// Physical pixels per logical unit.
    pub scale: f32,
}

/// The window size for `content` on `display`, with `chrome` around it:
/// never more than [`CAP`] of the monitor, never less than [`MIN_WINDOW`]
/// (the cap wins on a monitor too small for both).
pub fn fitted_window(content: ContentSize, display: Display, chrome: Chrome) -> Size {
    let monitor = display
        .monitor
        .and_then(sane_monitor)
        .unwrap_or(FALLBACK_MONITOR);
    let cap = Size::new(monitor.width * CAP, monitor.height * CAP);
    let wanted = match content {
        ContentSize::Pixels { width, height } => {
            let scale = sane_scale(display.scale).unwrap_or(1.0);
            picture(
                Size::new(width as f32 / scale, height as f32 / scale),
                cap,
                chrome,
            )
        }
        ContentSize::Logical(size) => picture(size, cap, chrome),
        ContentSize::Page { aspect } => page(aspect, monitor, cap, chrome),
        ContentSize::Text {
            columns,
            lines,
            metrics,
        } => {
            let width = columns as f32 * metrics.advance + chrome.width;
            let height = lines as f32 * metrics.line_height + chrome.height;
            Size::new(width, text_height(height, monitor))
        }
        ContentSize::Table(size) => Size::new(
            size.width + chrome.width,
            text_height(size.height + chrome.height, monitor),
        ),
        ContentSize::Model => {
            let height = monitor.height * MODEL_HEIGHT;
            let width = (height * 4.0 / 3.0).min(cap.width);
            Size::new(width, width * 3.0 / 4.0)
        }
        ContentSize::Card => CARD,
    };
    let clamp = |v: f32, min: f32, max: f32| {
        let v = if v.is_finite() { v } else { min };
        v.max(min).min(max).round()
    };
    Size::new(
        clamp(wanted.width, MIN_WINDOW.width, cap.width.floor()),
        clamp(wanted.height, MIN_WINDOW.height, cap.height.floor()),
    )
}

/// A monitor size as reported, raised to [`SMALLEST_MONITOR`]; `None` for
/// a report that is no size at all.
pub fn sane_monitor(m: Size) -> Option<Size> {
    let ok = |v: f32, max: f32| v.is_finite() && v >= 1.0 && v <= max;
    (ok(m.width, LARGEST_MONITOR.width) && ok(m.height, LARGEST_MONITOR.height)).then(|| {
        Size::new(
            m.width.max(SMALLEST_MONITOR.width),
            m.height.max(SMALLEST_MONITOR.height),
        )
    })
}

/// A display scale as reported; `None` for one no display has.
pub fn sane_scale(scale: f32) -> Option<f32> {
    (scale.is_finite() && (0.25..=8.0).contains(&scale)).then_some(scale)
}

/// A picture's window: its own size when that fits inside the cap,
/// otherwise scaled down to fit with its shape kept. The only floor is the
/// window minimum, so a banner gets a short, wide window.
fn picture(content: Size, cap: Size, chrome: Chrome) -> Size {
    let room = Size::new(
        (cap.width - chrome.width).max(1.0),
        (cap.height - chrome.height).max(1.0),
    );
    let (mut w, mut h) = (content.width.max(1.0), content.height.max(1.0));
    if !(w.is_finite() && h.is_finite()) {
        return CARD;
    }
    let shrink = (room.width / w).min(room.height / h).min(1.0);
    w *= shrink;
    h *= shrink;
    Size::new(w + chrome.width, h + chrome.height)
}

/// A page's window: [`PAGE_HEIGHT`] of the monitor tall, as wide as the
/// page's shape makes the content at that height, then held to the cap
/// with the shape kept.
fn page(aspect: f32, monitor: Size, cap: Size, chrome: Chrome) -> Size {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        LETTER_ASPECT
    };
    let mut content_h = (monitor.height * PAGE_HEIGHT).min(cap.height) - chrome.height;
    let mut width = content_h * aspect + chrome.width;
    if width > cap.width {
        width = cap.width;
        content_h = (width - chrome.width) / aspect;
    }
    Size::new(width, content_h + chrome.height)
}

/// A text window's height: the content's, between [`TEXT_MIN_HEIGHT`] and
/// [`TEXT_HEIGHT`] of the monitor.
fn text_height(content: f32, monitor: Size) -> f32 {
    content
        .max(TEXT_MIN_HEIGHT)
        .min(monitor.height * TEXT_HEIGHT)
}

/// What libcosmic's window template pads a main window's content with, at
/// each side and below (one more when maximized).
pub const TEMPLATE_PADDING: f32 = 7.0;

/// One step of Ctrl+= or Ctrl+-: the window grows or shrinks by this much.
pub const SCALE_STEP: f32 = 1.1;
/// The user's scale stays within these bounds: a smaller or larger factor
/// is a broken measurement, not a wish.
const SCALES: std::ops::RangeInclusive<f32> = 0.1..=10.0;

/// How much larger than fitted the user made a window of `size`: one factor
/// for both axes, the geometric mean of the two axes' ratios, so a corner
/// drag gives its own factor exactly and a one-edge drag counts half as
/// much in area. One factor keeps every later file's own shape: a banner
/// stays a banner however the user stretched the window before it.
pub fn user_scale(size: Size, fitted: Size) -> f32 {
    let ratio = |a: f32, b: f32| if b > 0.0 { a / b } else { 1.0 };
    let scale = (ratio(size.width, fitted.width) * ratio(size.height, fitted.height)).sqrt();
    if scale.is_finite() {
        scale.clamp(*SCALES.start(), *SCALES.end())
    } else {
        1.0
    }
}

/// `fitted` grown or shrunk by the user's `scale` with its shape kept, no
/// larger than `bounds` on either axis and no smaller than [`MIN_WINDOW`].
pub fn scaled(fitted: Size, scale: f32, bounds: Size) -> Size {
    let scale = if scale.is_finite() {
        scale.clamp(*SCALES.start(), *SCALES.end())
    } else {
        1.0
    };
    let room = |b: f32, f: f32| if f > 0.0 { b / f } else { scale };
    let scale = scale
        .min(room(bounds.width, fitted.width))
        .min(room(bounds.height, fitted.height));
    let axis = |f: f32, min: f32, max: f32| (f * scale).max(min).min(max.max(min)).round();
    Size::new(
        axis(fitted.width, MIN_WINDOW.width, bounds.width),
        axis(fitted.height, MIN_WINDOW.height, bounds.height),
    )
}

/// The size one Ctrl+= (`grow`) or Ctrl+- step makes of `size`: both axes
/// by [`SCALE_STEP`], held to `bounds` and [`MIN_WINDOW`] with the shape kept.
pub fn stepped(size: Size, grow: bool, bounds: Size) -> Size {
    let step = if grow { SCALE_STEP } else { 1.0 / SCALE_STEP };
    scaled(size, step, bounds)
}

/// A window edge or corner the user can drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Edge {
    /// Which way the held edge moves the width and the height: -1 for the
    /// left or top edge, 1 for the right or bottom edge, 0 for neither.
    fn signs(self) -> (f32, f32) {
        match self {
            Edge::Top => (0.0, -1.0),
            Edge::Bottom => (0.0, 1.0),
            Edge::Left => (-1.0, 0.0),
            Edge::Right => (1.0, 0.0),
            Edge::TopLeft => (-1.0, -1.0),
            Edge::TopRight => (1.0, -1.0),
            Edge::BottomLeft => (-1.0, 1.0),
            Edge::BottomRight => (1.0, 1.0),
        }
    }
}

/// An edge drag on a window the compositor keeps centered, so a size change
/// moves both opposite edges by half of it: the window changes by twice the
/// pointer's movement and the held edge stays under the pointer.
///
/// For the drag the app spreads its surface over the free area and draws
/// the window inside it, so the surface stays put while the window
/// changes. Pointer positions are the surface's own coordinates. While a
/// button is held the compositor keeps reporting the pointer to the
/// surface, measured from where the surface was the last time the pointer
/// was over it, so the first reports after the surface spreads can be read
/// two ways: from the surface as it is now, or from the surface it was.
/// [`Drag::moved`] takes the reading nearest the pointer's last position:
/// the two differ by half the spread, far more than a pointer moves
/// between reports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    edge: Edge,
    /// The window's size when the drag started.
    start: Size,
    /// The pointer's first position, from the window's center.
    grabbed: (f32, f32),
    /// The pointer's last position, from the window's center.
    last: (f32, f32),
    /// The window's size the last time the pointer was over it.
    located: Size,
}

impl Drag {
    /// A drag of `edge` started with the pointer at `point` on a window of
    /// `size`.
    pub fn new(edge: Edge, size: Size, point: (f32, f32)) -> Self {
        let grabbed = (point.0 - size.width / 2.0, point.1 - size.height / 2.0);
        Self {
            edge,
            start: size,
            grabbed,
            last: grabbed,
            located: size,
        }
    }

    /// The edge being dragged.
    pub fn edge(&self) -> Edge {
        self.edge
    }

    /// The pointer moved to `point` while the window is `size`: the size
    /// that puts the held edge under the pointer, within `min` and `max`.
    pub fn moved(&mut self, point: (f32, f32), size: Size, min: Size, max: Size) -> Size {
        let from = |s: Size| (point.0 - s.width / 2.0, point.1 - s.height / 2.0);
        // From the surface as the app has it now, or from the one the
        // compositor last placed under the pointer. Containment cannot
        // tell them apart: between the configure that spreads the surface
        // and the commit that moves it, both readings fall inside it.
        let now = from(size);
        let then = from(self.located);
        let distance = |o: (f32, f32)| (o.0 - self.last.0).hypot(o.1 - self.last.1);
        let over = distance(now) <= distance(then);
        let offset = if over {
            self.located = size;
            now
        } else {
            then
        };
        self.last = offset;
        let (sx, sy) = self.edge.signs();
        let axis = |start: f32, sign: f32, now: f32, grabbed: f32, min: f32, max: f32| {
            (start + 2.0 * sign * (now - grabbed))
                .max(min)
                .min(max.max(min))
                .round()
        };
        Size::new(
            axis(
                self.start.width,
                sx,
                offset.0,
                self.grabbed.0,
                min.width,
                max.width,
            ),
            axis(
                self.start.height,
                sy,
                offset.1,
                self.grabbed.1,
                min.height,
                max.height,
            ),
        )
    }
}

/// Where a window size change came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The answer to a size the app asked for.
    Ours,
    /// The user resized it.
    User,
    /// The size did not change.
    Same,
    /// Soon after a request, the compositor chose a size of its own: it lays
    /// the window out (a tile, a snapped half), and the app stops asking.
    Overridden,
}

/// A request unanswered for this long is not coming back; a size reported
/// while one is outstanding is the compositor's answer to it.
pub const ANSWER_TIME: Duration = Duration::from_millis(1000);
/// A size this soon after a request the window applied, other than the one
/// asked for, is the compositor's layout taking the window back. Later, it
/// is the user's.
pub const OVERRIDE_TIME: Duration = Duration::from_millis(250);
/// A user resize this recent may still be in progress.
pub const USER_RESIZING: Duration = Duration::from_millis(400);
/// Sizes this close (logical units) are the same size.
const SAME: f32 = 2.0;

fn same(a: Size, b: Size) -> bool {
    (a.width - b.width).abs() <= SAME && (a.height - b.height).abs() <= SAME
}

/// Whether `got` is no larger than `want` on either axis: `want` trimmed to
/// what the compositor or window manager allows.
fn trimmed(want: Size, got: Size) -> bool {
    got.width <= want.width + SAME && got.height <= want.height + SAME
}

/// Tells the app's own resizes from the user's and the compositor's, and
/// decides when the file on show may still resize the window. A user resize
/// holds for the file it happened on; the next file is sized again (at the
/// user's scale, which the app keeps: see [`user_scale`]). A
/// compositor that overrides a request owns the size for the rest of that
/// file; one that overrides the requests of [`OVERRIDDEN_FILES`] files in a
/// row owns it until a new window opens. A size trimmed to fit the screen
/// (the request's, or a new window's) is not an override: the window took
/// what it asked for, as far as it fits.
#[derive(Clone, Debug, Default)]
pub struct Tracker {
    /// The window's size as last reported (or as created).
    current: Option<Size>,
    /// Sizes asked for and not yet reported, with when, oldest first.
    asked: Vec<(Size, Instant)>,
    /// When the last request was sent.
    last_ask: Option<Instant>,
    /// The user resized the window while the current file was on show.
    user_resized: bool,
    /// When the user last resized the window.
    last_user_resize: Option<Instant>,
    /// The current file's final size has been asked for.
    fitted: bool,
    /// The compositor answered a request for the current file with a size
    /// of its own.
    overridden: bool,
    /// Files in a row whose request the compositor overrode.
    overridden_files: u32,
    /// The window has reported a size other than the one it opened at.
    placed: bool,
    /// When the window opened.
    opened_at: Option<Instant>,
}

/// Tells which of the user's resizes set their scale: an edge drag does; a
/// maximize, full screen or tile does not, nor does the size the window
/// comes back to when one ends.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScaleSource {
    /// The last size reported was maximized or full screen.
    held: bool,
}

impl ScaleSource {
    /// The window reported a size, `held` (maximized or full screen) or
    /// not; `dragged` says the user dragged it there. Every report goes
    /// through here. Returns whether the size sets the user's scale.
    pub fn sets_scale(&mut self, held: bool, dragged: bool) -> bool {
        let left = std::mem::replace(&mut self.held, held);
        dragged && !held && !left
    }
}

/// A compositor that overrides this many files in a row lays the window
/// out: a tiling window manager, where each further request would only
/// flash the window. Fewer is a one-off adjustment, such as a window
/// manager keeping a large window clear of a panel.
pub const OVERRIDDEN_FILES: u32 = 2;

impl Tracker {
    /// A window was created at `size`, at `now`.
    pub fn window_opened(&mut self, size: Size, now: Instant) {
        *self = Self {
            current: Some(size),
            last_user_resize: self.last_user_resize,
            opened_at: Some(now),
            ..Self::default()
        };
    }

    /// A new file is on show: it gets its own size, whatever the user did
    /// to the last one.
    pub fn file_shown(&mut self) {
        self.user_resized = false;
        self.fitted = false;
        self.overridden = false;
    }

    /// The user chose the window's size through the app (an edge drag the
    /// app carries out, a resize key): it holds for the file on show.
    pub fn user_sized(&mut self, now: Instant) {
        self.user_resized = true;
        self.last_user_resize = Some(now);
    }

    /// The file on show is sized again, whatever the user did to it.
    pub fn refit(&mut self) {
        self.file_shown();
        self.last_user_resize = None;
    }

    /// The monitor's size, or the shape of the file on show, changed: the
    /// file is sized again unless the user has sized it.
    pub fn size_again(&mut self) {
        self.fitted = false;
    }

    /// Whether the current file may still ask for a size: its final size
    /// has not been asked for, the user has not resized it, and no user
    /// resize is under way.
    pub fn wants_fit(&self, now: Instant) -> bool {
        self.may_fit() && !self.user_resizing(now)
    }

    /// How long until the current file may ask for its size, when only a
    /// user resize still under way holds it back.
    pub fn quiet_left(&self, now: Instant) -> Option<Duration> {
        let since = now.saturating_duration_since(self.last_user_resize?);
        (self.may_fit() && since < USER_RESIZING).then(|| USER_RESIZING - since)
    }

    fn may_fit(&self) -> bool {
        !self.fitted
            && !self.overridden
            && self.overridden_files < OVERRIDDEN_FILES
            && !self.user_resized
    }

    fn user_resizing(&self, now: Instant) -> bool {
        self.last_user_resize
            .is_some_and(|t| now.saturating_duration_since(t) < USER_RESIZING)
    }

    /// Records a size about to be asked for; `final_size` marks the file's
    /// real size rather than its kind's stand-in. Returns whether the
    /// request needs sending: a window already that size gets none.
    pub fn ask(&mut self, size: Size, final_size: bool, now: Instant) -> bool {
        if final_size {
            self.fitted = true;
        }
        self.asked
            .retain(|&(_, at)| now.saturating_duration_since(at) < ANSWER_TIME);
        // The size the window is headed for: the last one asked for while
        // it is in flight, else the size it reported.
        let headed = self.asked.last().map(|&(want, _)| want).or(self.current);
        if headed.is_some_and(|c| same(c, size)) {
            return false;
        }
        self.asked.push((size, now));
        self.last_ask = Some(now);
        true
    }

    /// The window reported `size`; says whose change it was.
    pub fn observed(&mut self, size: Size, now: Instant) -> Origin {
        let previous = self.current.replace(size);
        if let Some(i) = self.asked.iter().position(|&(want, _)| same(size, want)) {
            // Sizes asked for before this one were passed over.
            self.asked.drain(..=i);
            return self.ours();
        }
        // The first report of a window is its opening size, not a resize.
        if previous.is_none_or(|p| same(p, size)) {
            return Origin::Same;
        }
        let since = |at: Instant| now.saturating_duration_since(at);
        let first_placed = !std::mem::replace(&mut self.placed, true);
        let opening = self.opened_at.is_some_and(|at| since(at) < ANSWER_TIME);
        // A new window the compositor kept inside the screen's free area,
        // as it mapped it.
        if first_placed
            && opening
            && self.last_ask.is_none()
            && previous.is_some_and(|p| trimmed(p, size))
        {
            return Origin::Ours;
        }
        let answering = self.asked.iter().any(|&(_, at)| since(at) < ANSWER_TIME);
        let just_asked = self.last_ask.is_some_and(|at| since(at) < OVERRIDE_TIME);
        let wanted = self.asked.last().map(|&(want, _)| want);
        self.asked.clear();
        if answering || just_asked {
            if wanted.is_some_and(|want| trimmed(want, size)) {
                return self.ours();
            }
            if !self.overridden {
                self.overridden_files += 1;
            }
            self.overridden = true;
            return Origin::Overridden;
        }
        self.user_resized = true;
        self.last_user_resize = Some(now);
        Origin::User
    }

    /// A request was answered with the size asked for, or as much of it
    /// as fits.
    fn ours(&mut self) -> Origin {
        self.placed = true;
        self.overridden_files = 0;
        Origin::Ours
    }
}

/// The monitor and scale a window is sized for: remembered from an earlier
/// run until the backend reports them for this window. A report that
/// changes either means the file on show is sized again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// The monitor's logical size, when known or remembered.
    pub monitor: Option<Size>,
    /// The window's display scale (physical pixels per logical unit,
    /// without the app's own scale).
    pub scale: f32,
    /// The backend has reported the monitor for the current window.
    confirmed: bool,
}

impl Screen {
    /// Starts from what an earlier run saw, if anything.
    pub fn new(seen: Option<memory::Seen>) -> Self {
        Self {
            monitor: seen.map(|s| s.monitor),
            scale: seen.map_or(1.0, |s| s.scale),
            confirmed: false,
        }
    }

    /// A new window: its monitor is not known until the backend says.
    pub fn window_opened(&mut self) {
        self.confirmed = false;
    }

    /// Whether the backend has reported this window's monitor; until it
    /// has, the app keeps asking.
    pub fn confirmed(&self) -> bool {
        self.confirmed
    }

    /// The backend answered a monitor query (`None`: it cannot tell yet).
    /// Returns whether the monitor changed.
    pub fn monitor_reported(&mut self, answer: Option<Size>) -> bool {
        let Some(size) = answer.and_then(sane_monitor) else {
            return false;
        };
        self.confirmed = true;
        let changed = self.monitor.is_none_or(|m| {
            (m.width - size.width).abs() > 1.0 || (m.height - size.height).abs() > 1.0
        });
        self.monitor = Some(size);
        changed
    }

    /// The backend reported the window's scale. Returns whether it changed.
    pub fn scale_reported(&mut self, scale: f32) -> bool {
        let Some(scale) = sane_scale(scale) else {
            return false;
        };
        let changed = (scale - self.scale).abs() > f32::EPSILON;
        self.scale = scale;
        changed
    }

    /// What to remember for the next window: only a monitor the backend
    /// reported.
    pub fn to_remember(&self) -> Option<memory::Seen> {
        let monitor = self.monitor.filter(|_| self.confirmed)?;
        Some(memory::Seen {
            monitor,
            scale: self.scale,
        })
    }
}

/// The monitor and display scale last seen, kept on disk so a new window
/// opens at its file's size before the backend can report the monitor.
pub mod memory {
    use cosmic::iced::Size;
    use std::path::{Path, PathBuf};

    /// A monitor's logical size and the display's pixels per logical unit.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Seen {
        pub monitor: Size,
        pub scale: f32,
    }

    fn file() -> Option<PathBuf> {
        Some(crate::cache_dir()?.join("display"))
    }

    /// What was last stored, if anything sensible was.
    pub fn recall() -> Option<Seen> {
        recall_from(&file()?)
    }

    /// Stores `seen` for the next window; a failure only costs that window
    /// its first size.
    pub fn store(seen: Seen) {
        if let Some(path) = file() {
            store_at(&path, seen);
        }
    }

    pub fn recall_from(path: &Path) -> Option<Seen> {
        parse(&std::fs::read_to_string(path).ok()?)
    }

    /// Writes a temporary file and renames it over `path`, so a reader
    /// sees the old contents or the new, never part of them.
    pub fn store_at(path: &Path, seen: Seen) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".{}.tmp", std::process::id()));
        let tmp = PathBuf::from(tmp);
        if std::fs::write(&tmp, format(seen)).is_ok() && std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    /// `"width height scale"`.
    fn format(seen: Seen) -> String {
        format!(
            "{} {} {}\n",
            seen.monitor.width, seen.monitor.height, seen.scale
        )
    }

    fn parse(text: &str) -> Option<Seen> {
        let mut fields = text.split_whitespace().map(str::parse::<f32>);
        let (w, h, scale) = (
            fields.next()?.ok()?,
            fields.next()?.ok()?,
            fields.next()?.ok()?,
        );
        let monitor = Size::new(w, h);
        (super::sane_monitor(monitor) == Some(monitor) && super::sane_scale(scale).is_some())
            .then_some(Seen { monitor, scale })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn what_is_stored_is_recalled() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("sub").join("display");
            let seen = Seen {
                monitor: Size::new(3072.0, 1728.0),
                scale: 1.25,
            };
            store_at(&path, seen);
            assert_eq!(recall_from(&path), Some(seen));
            // Stored again over the old one, with nothing left beside it.
            let moved = Seen {
                monitor: Size::new(1280.0, 800.0),
                scale: 1.0,
            };
            store_at(&path, moved);
            assert_eq!(recall_from(&path), Some(moved));
            let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(names, ["display"]);
        }

        #[test]
        fn a_missing_or_damaged_file_recalls_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("display");
            assert_eq!(recall_from(&path), None);
            for junk in [
                "",
                "1920",
                "1920 1080",
                "a b c",
                "0 1080 1",
                "1920 1080 -1",
                "NaN 1 1",
                "1e30 1e30 1",
                "1920 1080 0.0001",
                "1920 1080 1e9",
                "100 50 1",
            ] {
                std::fs::write(&path, junk).unwrap();
                assert_eq!(recall_from(&path), None, "{junk:?}");
            }
        }
    }
}

/// Text measured with the renderer's own font system, so a window sized
/// for N columns holds N columns.
pub mod measure {
    use super::TextMetrics;
    use cosmic::iced::advanced::text::{Paragraph as _, Renderer};
    use cosmic::iced::{Font, Pixels, Size};

    type Paragraph = <cosmic::Renderer as Renderer>::Paragraph;

    /// `widget::text::body`'s font size and line height.
    pub const BODY_SIZE: f32 = 14.0;
    pub const BODY_LINE_HEIGHT: f32 = 21.0;

    /// The laid-out size of `text`, unwrapped.
    pub fn block(
        text: &str,
        font: Font,
        size: f32,
        line_height: cosmic::iced::widget::text::LineHeight,
    ) -> Size {
        use cosmic::iced::advanced::text::{Alignment, Ellipsize, Shaping, Text, Wrapping};
        let paragraph = Paragraph::with_text(Text {
            content: text,
            bounds: Size::INFINITE,
            size: Pixels(size),
            line_height,
            font,
            align_x: Alignment::Default,
            align_y: cosmic::iced::alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::None,
            ellipsize: Ellipsize::None,
        });
        paragraph.min_bounds()
    }

    /// One column's advance (from a run of 100 zeros) and one line's height
    /// (from the difference between two lines and one) of `font`.
    pub fn metrics(
        font: Font,
        size: f32,
        line_height: cosmic::iced::widget::text::LineHeight,
    ) -> TextMetrics {
        let run = block(&"0".repeat(100), font, size, line_height);
        let two = block("0\n0", font, size, line_height);
        let one = block("0", font, size, line_height);
        TextMetrics {
            advance: run.width / 100.0,
            line_height: (two.height - one.height).max(1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: Size = Size::new(1920.0, 1080.0);
    const NO_CHROME: Chrome = Chrome {
        width: 0.0,
        height: 0.0,
    };
    const HEADER: Chrome = Chrome {
        width: 0.0,
        height: 47.0,
    };

    fn on(monitor: Size) -> Display {
        Display {
            monitor: Some(monitor),
            scale: 1.0,
        }
    }

    fn px(width: u32, height: u32) -> ContentSize {
        ContentSize::Pixels { width, height }
    }

    fn aspect(s: Size) -> f32 {
        s.width / s.height
    }

    fn assert_within_cap(s: Size, monitor: Size) {
        assert!(
            s.width <= monitor.width * CAP,
            "{s:?} wider than the cap of {monitor:?}"
        );
        assert!(
            s.height <= monitor.height * CAP,
            "{s:?} taller than the cap of {monitor:?}"
        );
    }

    #[test]
    fn an_image_that_fits_opens_at_its_own_size_plus_the_header() {
        let s = fitted_window(px(800, 500), on(HD), HEADER);
        assert_eq!(s, Size::new(800.0, 547.0));
    }

    #[test]
    fn a_large_image_shrinks_inside_the_cap_with_its_shape_kept() {
        let s = fitted_window(px(4000, 3000), on(HD), HEADER);
        assert_within_cap(s, HD);
        // Height is the binding side: 972 - 47 = 925 for the picture.
        assert_eq!(s.height, 972.0);
        let shown = Size::new(s.width, s.height - HEADER.height);
        assert!((aspect(shown) - 4.0 / 3.0).abs() < 0.01, "{shown:?}");
    }

    #[test]
    fn a_wide_image_is_held_to_the_cap_width() {
        let s = fitted_window(px(3000, 1000), on(HD), NO_CHROME);
        assert_eq!(s.width, 1728.0);
        assert_eq!(s.height, 576.0);
    }

    #[test]
    fn hidpi_shows_physical_pixels_one_to_one() {
        let display = Display {
            monitor: Some(HD),
            scale: 2.0,
        };
        assert_eq!(
            fitted_window(px(1200, 800), display, NO_CHROME),
            Size::new(600.0, 400.0)
        );
        let display = Display {
            monitor: Some(HD),
            scale: 1.25,
        };
        assert_eq!(
            fitted_window(px(1000, 1000), display, NO_CHROME),
            Size::new(800.0, 800.0)
        );
    }

    #[test]
    fn a_bad_scale_counts_as_one() {
        for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let display = Display {
                monitor: Some(HD),
                scale,
            };
            assert_eq!(
                fitted_window(px(600, 400), display, NO_CHROME),
                Size::new(600.0, 400.0),
                "scale {scale}"
            );
        }
    }

    #[test]
    fn a_tiny_image_opens_the_minimum_window() {
        assert_eq!(fitted_window(px(16, 16), on(HD), NO_CHROME), MIN_WINDOW);
        assert_eq!(fitted_window(px(100, 50), on(HD), HEADER), MIN_WINDOW);
    }

    #[test]
    fn a_wide_image_is_no_taller_than_its_picture_plus_chrome() {
        // 1600x400 into a 900x700 screen's 810x630 cap: 810x202.5 of picture.
        let s = fitted_window(px(1600, 400), on(Size::new(900.0, 700.0)), HEADER);
        assert_eq!(s, Size::new(810.0, 250.0));
    }

    #[test]
    fn an_extreme_banner_spans_the_cap_at_the_minimum_height() {
        // 1728x8.6 of picture plus the header is under the window minimum.
        let s = fitted_window(px(10000, 50), on(HD), HEADER);
        assert_eq!(s, Size::new(1728.0, MIN_WINDOW.height));
    }

    #[test]
    fn an_extreme_strip_spans_the_cap_height_at_the_minimum_width() {
        let s = fitted_window(px(50, 10000), on(HD), HEADER);
        assert_eq!(s, Size::new(360.0, 972.0));
    }

    #[test]
    fn nothing_exceeds_the_cap_on_any_monitor() {
        let monitors = [
            Size::new(800.0, 600.0),
            HD,
            Size::new(3840.0, 2160.0),
            Size::new(1080.0, 1920.0),
            SMALLEST_MONITOR,
        ];
        let contents = [
            px(1, 1),
            px(100_000, 100_000),
            px(100_000, 3),
            px(3, 100_000),
            ContentSize::Logical(Size::new(9999.0, 12.0)),
            ContentSize::Page { aspect: 0.01 },
            ContentSize::Page { aspect: 100.0 },
            ContentSize::Text {
                columns: 400,
                lines: 9000,
                metrics: TextMetrics {
                    advance: 9.0,
                    line_height: 20.0,
                },
            },
            ContentSize::Table(Size::new(50_000.0, 50_000.0)),
            ContentSize::Model,
            ContentSize::Card,
        ];
        for monitor in monitors {
            for content in contents {
                let s = fitted_window(content, on(monitor), HEADER);
                assert_within_cap(s, monitor);
                assert!(
                    s.width >= MIN_WINDOW.width && s.height >= MIN_WINDOW.height,
                    "{content:?} on {monitor:?} gave {s:?}, under the minimum"
                );
            }
        }
    }

    #[test]
    fn a_missing_monitor_falls_back_to_a_small_laptop_screen() {
        let unknown = Display {
            monitor: None,
            scale: 1.0,
        };
        let s = fitted_window(px(4000, 4000), unknown, NO_CHROME);
        assert_eq!(s, Size::new(720.0, 720.0));
        assert_eq!(
            fitted_window(px(4000, 4000), unknown, NO_CHROME),
            fitted_window(px(4000, 4000), on(FALLBACK_MONITOR), NO_CHROME)
        );
        // A degenerate report counts as unknown.
        let zero = Display {
            monitor: Some(Size::new(0.0, 0.0)),
            scale: 1.0,
        };
        assert_eq!(fitted_window(px(4000, 4000), zero, NO_CHROME), s);
    }

    #[test]
    fn a_tiny_or_absurd_monitor_report_still_gives_a_usable_window() {
        // 1x1 counts as the smallest monitor: 90% of 640x480.
        let tiny = fitted_window(px(4000, 4000), on(Size::new(1.0, 1.0)), NO_CHROME);
        assert_eq!(tiny, Size::new(432.0, 432.0));
        // Beyond any screen counts as unknown.
        let absurd = fitted_window(px(4000, 4000), on(Size::new(1e30, 1e30)), NO_CHROME);
        assert_eq!(absurd, Size::new(720.0, 720.0));
    }

    #[test]
    fn a_page_is_most_of_the_screen_tall_and_as_wide_as_its_shape() {
        let footer = Chrome {
            width: 0.0,
            height: 67.0,
        };
        let s = fitted_window(
            ContentSize::Page {
                aspect: LETTER_ASPECT,
            },
            on(HD),
            footer,
        );
        assert_eq!(s.height, 918.0);
        assert_eq!(s.width, ((918.0 - 67.0) * LETTER_ASPECT).round());
    }

    #[test]
    fn a_wide_page_is_held_to_the_cap_width_with_its_shape_kept() {
        let s = fitted_window(ContentSize::Page { aspect: 4.0 }, on(HD), HEADER);
        assert_eq!(s.width, 1728.0);
        assert_eq!(s.height, (1728.0 / 4.0 + 47.0_f32).round());
    }

    #[test]
    fn a_trimmed_page_makes_a_narrower_window() {
        let full = fitted_window(
            ContentSize::Page {
                aspect: LETTER_ASPECT,
            },
            on(HD),
            HEADER,
        );
        let trimmed = fitted_window(ContentSize::Page { aspect: 0.6 }, on(HD), HEADER);
        assert_eq!(full.height, trimmed.height);
        assert!(trimmed.width < full.width);
    }

    fn text(columns: u32, lines: u32) -> ContentSize {
        ContentSize::Text {
            columns,
            lines,
            metrics: TextMetrics {
                advance: 8.4,
                line_height: 20.0,
            },
        }
    }

    #[test]
    fn a_long_text_file_is_its_columns_wide_and_three_quarters_of_the_screen_tall() {
        let s = fitted_window(text(TEXT_COLUMNS, 5000), on(HD), HEADER);
        assert_eq!(s, Size::new(840.0, 810.0));
    }

    #[test]
    fn a_short_text_file_fits_its_lines_above_a_minimum() {
        let s = fitted_window(text(TEXT_COLUMNS, 20), on(HD), HEADER);
        assert_eq!(s.height, 447.0);
        let s = fitted_window(text(TEXT_COLUMNS, 2), on(HD), HEADER);
        assert_eq!(s.height, TEXT_MIN_HEIGHT);
    }

    #[test]
    fn markdown_is_narrower_than_code() {
        let md = fitted_window(text(MARKDOWN_COLUMNS, 100), on(HD), HEADER);
        let code = fitted_window(text(TEXT_COLUMNS, 100), on(HD), HEADER);
        assert!(md.width < code.width);
    }

    #[test]
    fn a_table_is_its_laid_out_size_within_the_caps() {
        let s = fitted_window(ContentSize::Table(Size::new(500.0, 300.0)), on(HD), HEADER);
        assert_eq!(s, Size::new(500.0, 347.0));
        let s = fitted_window(
            ContentSize::Table(Size::new(5000.0, 3000.0)),
            on(HD),
            HEADER,
        );
        assert_eq!(s, Size::new(1728.0, 810.0));
    }

    #[test]
    fn a_model_is_four_by_three_at_sixty_percent_of_the_screen_height() {
        let s = fitted_window(ContentSize::Model, on(HD), HEADER);
        assert_eq!(s, Size::new(864.0, 648.0));
        // A tall, narrow screen holds it to the cap width, still 4:3.
        let portrait = Size::new(800.0, 1600.0);
        let s = fitted_window(ContentSize::Model, on(portrait), HEADER);
        assert_eq!(s, Size::new(720.0, 540.0));
    }

    #[test]
    fn cards_are_a_medium_fixed_size() {
        assert_eq!(fitted_window(ContentSize::Card, on(HD), HEADER), CARD);
        // ...but never past the cap of a small screen.
        let small = Size::new(640.0, 480.0);
        assert_eq!(
            fitted_window(ContentSize::Card, on(small), HEADER),
            Size::new(576.0, 432.0)
        );
    }

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn our_own_resize_is_not_taken_for_the_users() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        assert!(t.ask(Size::new(800.0, 547.0), true, now));
        let later = now + Duration::from_secs(5);
        assert_eq!(t.observed(Size::new(800.0, 547.0), later), Origin::Ours);
        t.file_shown();
        assert!(t.wants_fit(later));
    }

    #[test]
    fn a_compositor_that_answers_with_its_own_size_owns_the_window() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        assert!(t.ask(Size::new(800.0, 547.0), true, now));
        // A tile's size instead of the one asked for.
        let soon = now + Duration::from_millis(50);
        assert_eq!(
            t.observed(Size::new(958.0, 1040.0), soon),
            Origin::Overridden
        );
        // The rest of this file asks no more.
        let later = soon + Duration::from_secs(5);
        t.size_again();
        assert!(!t.wants_fit(later));
        // The next file asks, and is overridden as well (another window
        // joined the layout): the window is the compositor's.
        t.file_shown();
        assert!(t.wants_fit(later));
        assert!(t.ask(Size::new(600.0, 900.0), true, later));
        let answered = later + Duration::from_millis(50);
        assert_eq!(
            t.observed(Size::new(638.0, 1040.0), answered),
            Origin::Overridden
        );
        t.file_shown();
        assert!(!t.wants_fit(answered + Duration::from_secs(5)));
        // A new window is sized again.
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        assert!(t.wants_fit(later));
    }

    #[test]
    fn the_compositor_overriding_our_answered_request_owns_the_window() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        t.ask(Size::new(800.0, 547.0), true, now);
        let applied = now + Duration::from_millis(5);
        assert_eq!(t.observed(Size::new(800.0, 547.0), applied), Origin::Ours);
        // The layout's configure follows the size the window applied.
        let configured = now + Duration::from_millis(40);
        assert_eq!(
            t.observed(Size::new(958.0, 1040.0), configured),
            Origin::Overridden
        );
        assert!(!t.wants_fit(configured + Duration::from_secs(5)));
    }

    #[test]
    fn a_one_off_override_does_not_stop_the_next_file_resizing_the_window() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        t.ask(Size::new(500.0, 300.0), true, now);
        // A window manager that sizes windows in steps rounds it up.
        let soon = now + Duration::from_millis(30);
        assert_eq!(
            t.observed(Size::new(510.0, 312.0), soon),
            Origin::Overridden
        );
        // The next file is answered as asked, and so the one after that
        // asks too, however many one-offs come.
        for i in 0..3 {
            let at = soon + Duration::from_secs(5 * (i + 1));
            t.file_shown();
            assert!(t.wants_fit(at), "file {i}");
            let want = Size::new(800.0 + i as f32 * 10.0, 600.0);
            assert!(t.ask(want, true, at));
            assert_eq!(
                t.observed(want, at + Duration::from_millis(30)),
                Origin::Ours
            );
            t.file_shown();
            let odd = Size::new(500.0, 300.0 + i as f32 * 10.0);
            assert!(t.ask(odd, true, at + Duration::from_secs(1)));
            let rounded = Size::new(510.0, 312.0 + i as f32 * 10.0);
            assert_eq!(
                t.observed(rounded, at + Duration::from_millis(1030)),
                Origin::Overridden
            );
        }
        t.file_shown();
        assert!(t.wants_fit(soon + Duration::from_secs(60)));
    }

    #[test]
    fn requests_trimmed_to_the_screen_keep_the_window_sized_by_each_file() {
        // An X11 window manager that keeps windows clear of its panel.
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        for i in 0..4 {
            let at = now + Duration::from_secs(5 * i);
            t.file_shown();
            assert!(t.wants_fit(at), "file {i}");
            let tall = Size::new(700.0 + i as f32 * 10.0, 1000.0);
            assert!(t.ask(tall, true, at));
            let fits = Size::new(tall.width, 960.0);
            let answered = at + Duration::from_millis(30);
            assert_eq!(t.observed(fits, answered), Origin::Ours, "file {i}");
        }
        // A small file still resizes the window.
        let later = now + Duration::from_secs(60);
        t.file_shown();
        assert!(t.wants_fit(later));
    }

    #[test]
    fn a_new_window_kept_inside_the_free_area_is_not_a_user_resize() {
        // cosmic-comp trims a new window to the screen less its panel.
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(720.0, 900.0), now);
        t.file_shown();
        assert!(!t.ask(Size::new(720.0, 900.0), true, now));
        let mapped = now + Duration::from_millis(200);
        assert_eq!(t.observed(Size::new(720.0, 900.0), mapped), Origin::Same);
        assert_eq!(t.observed(Size::new(720.0, 690.0), mapped), Origin::Ours);
        // Still sized by the app: a new monitor refits the file.
        t.size_again();
        assert!(t.wants_fit(mapped + Duration::from_secs(1)));
        // A later shrink with nothing asked is the user's.
        let drag = mapped + Duration::from_secs(5);
        assert_eq!(t.observed(Size::new(600.0, 600.0), drag), Origin::User);
    }

    #[test]
    fn a_user_shrink_after_the_window_opened_untrimmed_is_the_users() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(720.0, 900.0), now);
        t.file_shown();
        let mapped = now + Duration::from_millis(200);
        assert_eq!(t.observed(Size::new(720.0, 900.0), mapped), Origin::Same);
        // The user shrinks it while the monitor is still being confirmed.
        let drag = now + Duration::from_millis(1500);
        assert_eq!(t.observed(Size::new(600.0, 700.0), drag), Origin::User);
        t.size_again();
        assert!(!t.wants_fit(drag + Duration::from_secs(1)));
    }

    #[test]
    fn a_drag_soon_after_an_answered_request_is_the_users() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        t.ask(Size::new(800.0, 547.0), true, now);
        let applied = now + Duration::from_millis(5);
        assert_eq!(t.observed(Size::new(800.0, 547.0), applied), Origin::Ours);
        let drag = now + OVERRIDE_TIME + Duration::from_millis(50);
        assert_eq!(t.observed(Size::new(820.0, 560.0), drag), Origin::User);
        // The next file is sized again.
        t.file_shown();
        assert!(t.wants_fit(drag + USER_RESIZING));
    }

    #[test]
    fn going_back_before_the_window_answers_returns_to_the_first_size() {
        // A shown and fitted, Down to B, Up to A before B's size arrives.
        let now = t0();
        let mut t = Tracker::default();
        let (a, b) = (Size::new(800.0, 547.0), Size::new(360.0, 972.0));
        t.window_opened(a, now);
        t.file_shown();
        assert!(!t.ask(a, true, now));
        t.file_shown();
        assert!(t.ask(b, true, now));
        t.file_shown();
        assert!(t.ask(a, true, now + Duration::from_millis(30)));
        let reports = now + Duration::from_millis(60);
        assert_eq!(t.observed(b, reports), Origin::Ours);
        assert_eq!(t.observed(a, reports), Origin::Ours);
        // A's window, and nothing taken for the user's.
        t.file_shown();
        assert!(t.wants_fit(reports + USER_RESIZING));
    }

    #[test]
    fn a_user_resize_holds_for_that_file_only() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        // A stand-in size while the file loads.
        t.ask(Size::new(640.0, 560.0), false, now);
        let answer = now + Duration::from_millis(30);
        assert_eq!(t.observed(Size::new(640.0, 560.0), answer), Origin::Ours);
        assert!(t.wants_fit(answer));
        let drag = now + Duration::from_secs(2);
        assert_eq!(t.observed(Size::new(700.0, 600.0), drag), Origin::User);
        // The load lands: the user's size stands.
        assert!(!t.wants_fit(drag + Duration::from_secs(3)));
        // The next file is sized again once the drag is over.
        t.file_shown();
        assert!(t.wants_fit(drag + Duration::from_secs(3)));
    }

    #[test]
    fn no_resize_while_the_user_is_dragging_the_edge() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        assert_eq!(t.observed(Size::new(500.0, 600.0), now), Origin::User);
        t.file_shown();
        assert!(!t.wants_fit(now + Duration::from_millis(100)));
        assert!(t.wants_fit(now + USER_RESIZING));
    }

    #[test]
    fn a_late_report_of_another_size_is_the_users() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        t.ask(Size::new(800.0, 547.0), false, now);
        let late = now + ANSWER_TIME + Duration::from_millis(1);
        assert_eq!(t.observed(Size::new(900.0, 700.0), late), Origin::User);
        assert!(!t.wants_fit(late + Duration::from_secs(1)));
    }

    #[test]
    fn a_report_before_the_window_is_known_is_no_resize() {
        let now = t0();
        let mut t = Tracker::default();
        assert_eq!(t.observed(Size::new(480.0, 600.0), now), Origin::Same);
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        assert!(t.wants_fit(now));
    }

    #[test]
    fn a_repeated_report_of_the_same_size_is_no_resize() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        assert_eq!(t.observed(Size::new(480.0, 600.0), now), Origin::Same);
        assert!(t.wants_fit(now));
    }

    #[test]
    fn a_window_already_that_size_needs_no_request_but_is_fitted() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(640.0, 560.0), now);
        t.file_shown();
        assert!(!t.ask(Size::new(641.0, 560.0), true, now));
        assert!(!t.wants_fit(now));
    }

    #[test]
    fn a_stand_in_size_leaves_the_file_wanting_its_real_size() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        t.ask(Size::new(640.0, 560.0), false, now);
        assert!(t.wants_fit(now));
        t.ask(Size::new(900.0, 600.0), true, now);
        assert!(!t.wants_fit(now));
    }

    #[test]
    fn a_monitor_change_resizes_again_unless_the_user_sized_the_file() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0), now);
        t.file_shown();
        t.ask(Size::new(800.0, 600.0), true, now);
        t.size_again();
        assert!(t.wants_fit(now));
        let later = now + Duration::from_secs(5);
        t.observed(Size::new(800.0, 600.0), later);
        t.observed(Size::new(500.0, 500.0), later);
        t.size_again();
        assert!(!t.wants_fit(later + Duration::from_secs(1)));
    }

    const UHD: Size = Size::new(3840.0, 2160.0);
    const LAPTOP: Size = Size::new(1280.0, 800.0);

    fn remembered_4k() -> Screen {
        Screen::new(Some(memory::Seen {
            monitor: UHD,
            scale: 1.0,
        }))
    }

    #[test]
    fn a_remembered_monitor_is_corrected_by_the_backend_and_the_file_refit() {
        let now = t0();
        let mut screen = remembered_4k();
        let display = |s: &Screen| Display {
            monitor: s.monitor,
            scale: s.scale,
        };
        let photo = px(4000, 3000);
        // Created for the remembered 4K monitor before the backend can tell.
        let first = fitted_window(photo, display(&screen), HEADER);
        // 90% of 2160 tall; (1944 - header) x 4/3 wide.
        assert_eq!(first, Size::new(2529.0, 1944.0));
        let mut t = Tracker::default();
        screen.window_opened();
        t.window_opened(first, now);
        t.file_shown();
        assert!(!t.ask(first, true, now));
        // Not mapped yet: no answer, so the app keeps asking.
        assert!(!screen.monitor_reported(None));
        assert!(!screen.confirmed());
        assert_eq!(screen.to_remember(), None);
        // The backend names the laptop's screen.
        assert!(screen.monitor_reported(Some(LAPTOP)));
        assert!(screen.confirmed());
        t.size_again();
        assert!(t.wants_fit(now));
        let refit = fitted_window(photo, display(&screen), HEADER);
        assert_within_cap(refit, LAPTOP);
        assert!(t.ask(refit, true, now));
        // And the next window opens for the laptop.
        assert_eq!(
            screen.to_remember(),
            Some(memory::Seen {
                monitor: LAPTOP,
                scale: 1.0
            })
        );
    }

    #[test]
    fn a_changed_scale_is_a_change_and_the_same_report_is_not() {
        let mut screen = remembered_4k();
        assert!(screen.scale_reported(2.0));
        assert!(!screen.scale_reported(2.0));
        assert!(!screen.scale_reported(f32::NAN));
        assert!(!screen.scale_reported(0.0));
        assert_eq!(screen.scale, 2.0);
        assert!(screen.monitor_reported(Some(Size::new(1920.0, 1080.0))));
        assert!(!screen.monitor_reported(Some(Size::new(1920.5, 1080.0))));
    }

    #[test]
    fn a_new_window_asks_for_its_monitor_again() {
        let mut screen = remembered_4k();
        screen.monitor_reported(Some(UHD));
        assert!(screen.confirmed());
        screen.window_opened();
        assert!(!screen.confirmed());
        assert_eq!(screen.to_remember(), None);
    }

    #[test]
    fn measured_monospace_columns_are_wider_than_zero_and_lines_taller() {
        let m = measure::metrics(
            cosmic::font::mono(),
            14.0,
            cosmic::iced::widget::text::LineHeight::Absolute(21.0.into()),
        );
        assert!(m.advance > 4.0 && m.advance < 16.0, "{m:?}");
        assert!((m.line_height - 21.0).abs() < 0.5, "{m:?}");
    }

    #[test]
    fn a_corner_drag_gives_its_own_scale() {
        let s = user_scale(Size::new(1200.0, 900.0), Size::new(800.0, 600.0));
        assert!((s - 1.5).abs() < 1e-4, "{s}");
    }

    #[test]
    fn a_one_edge_drag_counts_as_half_the_area() {
        let s = user_scale(Size::new(1600.0, 600.0), Size::new(800.0, 600.0));
        assert!((s - 2f32.sqrt()).abs() < 1e-4, "{s}");
        let s = user_scale(Size::new(800.0, 300.0), Size::new(800.0, 600.0));
        assert!((s - 0.5f32.sqrt()).abs() < 1e-4, "{s}");
    }

    #[test]
    fn a_scale_against_no_size_is_no_scale() {
        assert_eq!(user_scale(Size::new(800.0, 600.0), Size::ZERO), 1.0);
        assert_eq!(
            scaled(Size::new(800.0, 600.0), f32::NAN, UHD),
            Size::new(800.0, 600.0)
        );
    }

    #[test]
    fn later_files_keep_their_own_shape_at_the_users_scale() {
        let banner = scaled(Size::new(1000.0, 200.0), 1.5, UHD);
        assert_eq!(banner, Size::new(1500.0, 300.0));
        let page = scaled(Size::new(600.0, 800.0), 1.5, UHD);
        assert_eq!(page, Size::new(900.0, 1200.0));
    }

    #[test]
    fn a_scaled_window_stops_at_the_free_area_with_its_shape_kept() {
        let free = Size::new(1280.0, 1000.0);
        // 2x would be 1600 wide: width binds at 1.6x.
        assert_eq!(
            scaled(Size::new(800.0, 600.0), 2.0, free),
            Size::new(1280.0, 960.0)
        );
        // A window already filling the free area stays as it is.
        assert_eq!(scaled(free, 1.2, free), free);
    }

    #[test]
    fn a_scaled_down_window_keeps_the_minimum() {
        let s = scaled(Size::new(400.0, 200.0), 0.5, UHD);
        assert_eq!(s, MIN_WINDOW);
    }

    #[test]
    fn ctrl_plus_grows_by_a_tenth_and_ctrl_minus_takes_it_back() {
        let grown = stepped(Size::new(1000.0, 500.0), true, UHD);
        assert_eq!(grown, Size::new(1100.0, 550.0));
        assert_eq!(stepped(grown, false, UHD), Size::new(1000.0, 500.0));
        // At the free area's edge a step grows no further.
        let free = Size::new(1100.0, 1000.0);
        assert_eq!(stepped(grown, true, free), grown);
    }

    /// A compositor that keeps a window centered on `center` and, while a
    /// button is held, reports the pointer from where the window was the
    /// last time the pointer was over it.
    struct Centered {
        center: (f32, f32),
        size: Size,
        measured_from: (f32, f32),
    }

    impl Centered {
        fn new(center: (f32, f32), size: Size) -> Self {
            let mut c = Self {
                center,
                size,
                measured_from: (0.0, 0.0),
            };
            c.measured_from = c.top_left();
            c
        }

        fn top_left(&self) -> (f32, f32) {
            (
                self.center.0 - self.size.width / 2.0,
                self.center.1 - self.size.height / 2.0,
            )
        }

        fn pointer(&mut self, at: (f32, f32)) -> (f32, f32) {
            let tl = self.top_left();
            let over = (tl.0..tl.0 + self.size.width).contains(&at.0)
                && (tl.1..tl.1 + self.size.height).contains(&at.1);
            if over {
                self.measured_from = tl;
            }
            (at.0 - self.measured_from.0, at.1 - self.measured_from.1)
        }
    }

    const ANY: Size = Size::new(1.0, 1.0);

    /// The free area, centered like the window at (1000, 600).
    const FREE: Size = Size::new(1800.0, 1100.0);

    /// Drags `edge` along `path` (screen positions) on a window of `size`
    /// centered at (1000, 600). The drag takes its grip at the first report.
    /// The app learns the spread over [`FREE`] `lag` reports later, and the
    /// compositor moves the surface `gap` reports after that (the
    /// configure arrives before the spread buffer is committed). Returns,
    /// for each report, the window size the drag gives.
    fn drag_with_gap(
        edge: Edge,
        size: Size,
        path: &[(f32, f32)],
        lag: usize,
        gap: usize,
    ) -> Vec<Size> {
        let mut screen = Centered::new((1000.0, 600.0), size);
        let mut drag = Drag::new(edge, size, screen.pointer(path[0]));
        let mut app_size = size;
        let mut sizes = Vec::new();
        for (i, &at) in path.iter().enumerate().skip(1) {
            if i == lag + 1 {
                app_size = FREE;
            }
            if i == lag + 1 + gap {
                screen.size = FREE;
            }
            let local = screen.pointer(at);
            sizes.push(drag.moved(local, app_size, ANY, FREE));
        }
        sizes
    }

    fn drag(edge: Edge, size: Size, path: &[(f32, f32)], lag: usize) -> Vec<Size> {
        drag_with_gap(edge, size, path, lag, 0)
    }

    #[test]
    fn reports_between_the_spread_configure_and_its_commit_keep_the_edge() {
        // Gripped at the right edge, then moving in: the app already has
        // the spread size while the compositor still measures from the
        // window.
        let path: Vec<_> = (0..=12).map(|i| (1398.0 - 2.0 * i as f32, 600.0)).collect();
        for lag in 0..2 {
            for gap in 1..4 {
                let sizes = drag_with_gap(Edge::Right, Size::new(800.0, 600.0), &path, lag, gap);
                for (size, at) in sizes.iter().zip(&path[1..]) {
                    assert_eq!(
                        size.width,
                        2.0 * (at.0 + 2.0 - 1000.0),
                        "lag {lag} gap {gap} at {at:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_reviewers_replay_gives_784_not_the_minimum() {
        // An 800x600 window in a 1600x900 room, right edge gripped at 798
        // (window coordinates); the app holds the spread size, and the
        // report at 790 is still measured from the window.
        let mut d = Drag::new(Edge::Right, Size::new(800.0, 600.0), (798.0, 300.0));
        let room = Size::new(1600.0, 900.0);
        let size = d.moved((790.0, 300.0), room, MIN_WINDOW, room);
        assert_eq!(size.width, 784.0);
    }

    #[test]
    fn the_right_edge_follows_the_pointer_out_and_back() {
        // The grip is 2 px inside the right edge at 1400.
        let path: Vec<_> = (0..=40)
            .map(|i| (1398.0 + 3.0 * i as f32, 600.0))
            .chain((1..=60).map(|i| (1518.0 - 4.0 * i as f32, 600.0)))
            .collect();
        for lag in 0..3 {
            let sizes = drag(Edge::Right, Size::new(800.0, 600.0), &path, lag);
            for (size, at) in sizes.iter().zip(&path[1..]) {
                assert_eq!(
                    size.width,
                    2.0 * (at.0 + 2.0 - 1000.0),
                    "lag {lag} at {at:?}"
                );
                assert_eq!(size.height, 600.0);
            }
        }
    }

    #[test]
    fn a_pointer_off_the_window_before_the_surface_spreads_is_placed_right() {
        // 40 px a report: the pointer leaves the window at once.
        let path: Vec<_> = (0..=10)
            .map(|i| (1398.0 + 40.0 * i as f32, 600.0))
            .collect();
        for lag in 0..4 {
            let sizes = drag(Edge::Right, Size::new(800.0, 600.0), &path, lag);
            for (size, at) in sizes.iter().zip(&path[1..]) {
                assert_eq!(
                    size.width,
                    2.0 * (at.0 + 2.0 - 1000.0),
                    "lag {lag} at {at:?}"
                );
            }
        }
    }

    #[test]
    fn the_left_edge_and_a_corner_follow_the_pointer() {
        let path: Vec<_> = (0..=20)
            .map(|i| (602.0 - 10.0 * i as f32, 302.0 - 5.0 * i as f32))
            .collect();
        for lag in 0..3 {
            let sizes = drag(Edge::TopLeft, Size::new(800.0, 600.0), &path, lag);
            for (size, at) in sizes.iter().zip(&path[1..]) {
                assert_eq!(
                    size.width,
                    2.0 * (1000.0 - (at.0 - 2.0)),
                    "lag {lag} at {at:?}"
                );
                assert_eq!(
                    size.height,
                    2.0 * (600.0 - (at.1 - 2.0)),
                    "lag {lag} at {at:?}"
                );
            }
            let sizes = drag(Edge::Left, Size::new(800.0, 600.0), &path, lag);
            assert!(sizes.iter().all(|s| s.height == 600.0));
        }
    }

    #[test]
    fn a_pointer_past_the_free_area_holds_the_window_at_the_free_area() {
        // Over a panel right of the free area (which ends at 1900) before
        // the surface spreads, and still there after.
        let path = [
            (1398.0, 600.0),
            (1950.0, 600.0),
            (1955.0, 600.0),
            (1960.0, 600.0),
        ];
        for lag in 1..3 {
            let sizes = drag(Edge::Right, Size::new(800.0, 600.0), &path, lag);
            assert!(
                sizes.iter().all(|s| s.width == FREE.width),
                "lag {lag}: {sizes:?}"
            );
        }
    }

    #[test]
    fn a_drag_stops_at_the_minimum_and_the_free_area() {
        let mut d = Drag::new(Edge::BottomRight, Size::new(800.0, 600.0), (798.0, 598.0));
        let free = Size::new(1000.0, 700.0);
        assert_eq!(
            d.moved((2000.0, 2000.0), Size::new(800.0, 600.0), MIN_WINDOW, free),
            free
        );
        let mut d = Drag::new(Edge::BottomRight, Size::new(800.0, 600.0), (798.0, 598.0));
        assert_eq!(
            d.moved((10.0, 10.0), Size::new(800.0, 600.0), MIN_WINDOW, free),
            MIN_WINDOW
        );
    }

    #[test]
    fn only_a_drag_outside_a_maximize_or_full_screen_sets_the_scale() {
        let mut s = ScaleSource::default();
        assert!(s.sets_scale(false, true), "a drag");
        assert!(
            !s.sets_scale(false, false),
            "a tile or another unasked size"
        );
        assert!(!s.sets_scale(true, true), "maximized");
        assert!(!s.sets_scale(true, false), "still maximized, the next file");
        assert!(!s.sets_scale(false, true), "the size it comes back to");
        assert!(s.sets_scale(false, true), "a drag after that");
    }

    #[test]
    fn a_file_shown_during_a_user_resize_waits_out_the_quiet_time() {
        let now = Instant::now();
        let mut t = Tracker::default();
        t.window_opened(Size::new(800.0, 600.0), now);
        assert_eq!(t.quiet_left(now), None, "nothing to wait for");
        t.user_sized(now);
        assert_eq!(
            t.quiet_left(now),
            None,
            "the user's size holds for this file"
        );
        t.file_shown();
        let soon = now + Duration::from_millis(100);
        assert!(!t.wants_fit(soon));
        assert_eq!(
            t.quiet_left(soon),
            Some(USER_RESIZING - Duration::from_millis(100))
        );
        let later = now + USER_RESIZING;
        assert_eq!(t.quiet_left(later), None);
        assert!(t.wants_fit(later));
        t.ask(Size::new(500.0, 500.0), true, later);
        t.user_sized(later);
        t.file_shown();
        t.ask(Size::new(500.0, 500.0), true, later);
        assert_eq!(t.quiet_left(later), None, "already fitted");
    }
}
