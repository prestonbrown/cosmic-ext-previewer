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
/// An image's content area is at least this big on its short side, so a
/// tiny image never opens a sliver of a window.
pub const MIN_IMAGE_SIDE: f32 = 360.0;
/// Assumed when the monitor's size is not known (yet).
pub const FALLBACK_MONITOR: Size = Size::new(1280.0, 800.0);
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
        .filter(|m| {
            m.width >= 1.0 && m.height >= 1.0 && m.width.is_finite() && m.height.is_finite()
        })
        .unwrap_or(FALLBACK_MONITOR);
    let cap = Size::new(monitor.width * CAP, monitor.height * CAP);
    let wanted = match content {
        ContentSize::Pixels { width, height } => {
            let scale = if display.scale.is_finite() && display.scale > 0.0 {
                display.scale
            } else {
                1.0
            };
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

/// A picture's window: its own size when that fits inside the cap,
/// otherwise scaled down to fit with its shape kept; a small picture is
/// raised to [`MIN_IMAGE_SIDE`] on its short side, as far as the cap allows.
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
    let short = w.min(h);
    if short < MIN_IMAGE_SIDE {
        let grow = MIN_IMAGE_SIDE / short;
        w = (w * grow).min(room.width);
        h = (h * grow).min(room.height);
    }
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

/// Where a window size change came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The answer to a size the app asked for.
    Ours,
    /// The user (or the compositor on the user's behalf) resized it.
    User,
    /// The size did not change.
    Same,
}

/// Window size reports this soon after a request are its answer, even when
/// the compositor gave a different size than asked.
pub const ANSWER_TIME: Duration = Duration::from_millis(1000);
/// A user resize this recent may still be in progress.
pub const USER_RESIZING: Duration = Duration::from_millis(400);
/// Sizes this close (logical units) are the same size.
const SAME: f32 = 2.0;

fn same(a: Size, b: Size) -> bool {
    (a.width - b.width).abs() <= SAME && (a.height - b.height).abs() <= SAME
}

/// Tells the app's own resizes from the user's, and decides when the file on
/// show may still resize the window. A user resize holds for the file it
/// happened on; the next file is sized again.
#[derive(Clone, Debug, Default)]
pub struct Tracker {
    /// The window's size as last reported (or as created).
    current: Option<Size>,
    /// The size last asked for and when, until the window reports it.
    asked: Option<(Size, Instant)>,
    /// The user resized the window while the current file was on show.
    user_resized: bool,
    /// When the user last resized the window.
    last_user_resize: Option<Instant>,
    /// The current file's final size has been asked for.
    fitted: bool,
}

impl Tracker {
    /// A window was created at `size`.
    pub fn window_opened(&mut self, size: Size) {
        *self = Self {
            current: Some(size),
            last_user_resize: self.last_user_resize,
            ..Self::default()
        };
    }

    /// A new file is on show: it gets its own size, whatever the user did
    /// to the last one.
    pub fn file_shown(&mut self) {
        self.user_resized = false;
        self.fitted = false;
    }

    /// The monitor's size changed: the current file is sized again unless
    /// the user has sized it.
    pub fn monitor_changed(&mut self) {
        self.fitted = false;
    }

    /// Whether the current file may still ask for a size: its final size
    /// has not been asked for, the user has not resized it, and no user
    /// resize is under way.
    pub fn wants_fit(&self, now: Instant) -> bool {
        !self.fitted && !self.user_resized && !self.user_resizing(now)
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
        if self.current.is_some_and(|c| same(c, size)) {
            self.asked = None;
            return false;
        }
        self.asked = Some((size, now));
        true
    }

    /// The window reported `size`; says whose change it was.
    pub fn observed(&mut self, size: Size, now: Instant) -> Origin {
        let previous = self.current.replace(size);
        if let Some((want, at)) = self.asked {
            if same(size, want) {
                self.asked = None;
                return Origin::Ours;
            }
            if now.saturating_duration_since(at) < ANSWER_TIME {
                return Origin::Ours;
            }
            self.asked = None;
        }
        // The first report of a window is its opening size, not a resize.
        if previous.is_none_or(|p| same(p, size)) {
            return Origin::Same;
        }
        self.user_resized = true;
        self.last_user_resize = Some(now);
        Origin::User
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

    pub fn store_at(path: &Path, seen: Seen) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, format(seen));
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
        let sane = |v: f32| v.is_finite() && v > 0.0;
        (sane(w) && sane(h) && sane(scale) && w >= 1.0 && h >= 1.0).then(|| Seen {
            monitor: Size::new(w, h),
            scale,
        })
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
    fn a_tiny_image_opens_at_the_minimum_short_side() {
        assert_eq!(
            fitted_window(px(16, 16), on(HD), NO_CHROME),
            Size::new(360.0, 360.0)
        );
        // 2:1 keeps its shape while it grows.
        assert_eq!(
            fitted_window(px(100, 50), on(HD), HEADER),
            Size::new(720.0, 407.0)
        );
    }

    #[test]
    fn an_extreme_banner_spans_the_cap_and_keeps_a_usable_height() {
        let s = fitted_window(px(10000, 50), on(HD), HEADER);
        assert_eq!(s, Size::new(1728.0, 407.0));
    }

    #[test]
    fn an_extreme_strip_spans_the_cap_height_and_keeps_a_usable_width() {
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
            Size::new(300.0, 200.0),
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
                if monitor.width * CAP >= MIN_WINDOW.width
                    && monitor.height * CAP >= MIN_WINDOW.height
                {
                    assert!(
                        s.width >= MIN_WINDOW.width && s.height >= MIN_WINDOW.height,
                        "{content:?} on {monitor:?} gave {s:?}, under the minimum"
                    );
                }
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
        t.window_opened(Size::new(480.0, 600.0));
        t.file_shown();
        assert!(t.ask(Size::new(800.0, 547.0), true, now));
        let later = now + Duration::from_secs(5);
        assert_eq!(t.observed(Size::new(800.0, 547.0), later), Origin::Ours);
        t.file_shown();
        assert!(t.wants_fit(later));
    }

    #[test]
    fn the_compositors_answer_counts_as_ours_even_when_it_differs() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0));
        t.file_shown();
        t.ask(Size::new(800.0, 547.0), true, now);
        let soon = now + Duration::from_millis(50);
        assert_eq!(t.observed(Size::new(790.0, 540.0), soon), Origin::Ours);
    }

    #[test]
    fn a_user_resize_holds_for_that_file_only() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0));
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
        t.window_opened(Size::new(480.0, 600.0));
        assert_eq!(t.observed(Size::new(500.0, 600.0), now), Origin::User);
        t.file_shown();
        assert!(!t.wants_fit(now + Duration::from_millis(100)));
        assert!(t.wants_fit(now + USER_RESIZING));
    }

    #[test]
    fn a_late_report_of_another_size_is_the_users() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0));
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
        t.window_opened(Size::new(480.0, 600.0));
        t.file_shown();
        assert!(t.wants_fit(now));
    }

    #[test]
    fn a_repeated_report_of_the_same_size_is_no_resize() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0));
        t.file_shown();
        assert_eq!(t.observed(Size::new(480.0, 600.0), now), Origin::Same);
        assert!(t.wants_fit(now));
    }

    #[test]
    fn a_window_already_that_size_needs_no_request_but_is_fitted() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(640.0, 560.0));
        t.file_shown();
        assert!(!t.ask(Size::new(641.0, 560.0), true, now));
        assert!(!t.wants_fit(now));
    }

    #[test]
    fn a_stand_in_size_leaves_the_file_wanting_its_real_size() {
        let now = t0();
        let mut t = Tracker::default();
        t.window_opened(Size::new(480.0, 600.0));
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
        t.window_opened(Size::new(480.0, 600.0));
        t.file_shown();
        t.ask(Size::new(800.0, 600.0), true, now);
        t.monitor_changed();
        assert!(t.wants_fit(now));
        let later = now + Duration::from_secs(5);
        t.observed(Size::new(800.0, 600.0), later);
        t.observed(Size::new(500.0, 500.0), later);
        t.monitor_changed();
        assert!(!t.wants_fit(later + Duration::from_secs(1)));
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
}
