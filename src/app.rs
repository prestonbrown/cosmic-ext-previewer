use crate::about::{self, Drawer};
use crate::dbus::{self, Cmd, Out};
use crate::drag_tracker::DragTracker;
use crate::keys;
use crate::overlay;
use crate::quick_switch::{self, Switch};
use crate::registry::{self, Registry};
use crate::shortcuts::{self, Action, SizeKey};
use crate::start;
#[cfg(feature = "media")]
use crate::viewers::media;
#[cfg(feature = "pdf")]
use crate::viewers::pdf;
use crate::viewers::{
    anim, archive, font, gcode, image, info, jxl, load, markdown, mesh, office, raw, svg, table,
    text,
};
use crate::window_fit::{self, Chrome, ContentSize};
use cosmic::app::context_drawer::ContextDrawer;
use cosmic::app::{ApplicationExt, Task};
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::event::{self, Event, Status};
use cosmic::iced::keyboard;
use cosmic::iced::{Length, Rectangle, window};
use cosmic::{Application, Element, executor, widget};
use std::path::{Path, PathBuf};
use zbus::object_server::SignalEmitter;

pub struct Flags {
    pub opening: Opening,
    /// `--dbus-service`: own the bus name, create no window until the first
    /// `ShowFile`, exit when the preview window closes.
    pub dbus_service: bool,
    /// `--quick-preview`: standalone, plus the quick preview close call (Alt+Space
    /// again closes the window).
    pub quick_preview: bool,
}

/// The file a window opens on, chosen before the window exists so the
/// window can be created at the file's size rather than resize in view.
pub struct Opening {
    path: Option<PathBuf>,
    registry: Registry,
    active: ActiveViewer,
    /// The size to create the window at.
    pub size: cosmic::iced::Size,
}

impl Opening {
    /// Chooses the viewer for `path` (a missing file shows an info card)
    /// and sizes a window for it on the display the previewer last saw.
    pub fn new(path: Option<PathBuf>) -> Self {
        // A file that is not there keeps its name, for the title and the card.
        let path = path.map(|p| {
            std::fs::canonicalize(&p)
                .or_else(|_| std::path::absolute(&p))
                .unwrap_or(p)
        });
        let registry = build_registry();
        let active = match &path {
            Some(p) => choose(p, &registry),
            None => ActiveViewer::Start,
        };
        let size = opening_size(&active, remembered_display());
        Self {
            path,
            registry,
            active,
            size,
        }
    }
}

/// The display remembered from the last run. Only Wayland keeps one: there
/// the window draws its first frame at the size it was created at, while on
/// X11 the resize for the real monitor follows within milliseconds.
fn remembered_display() -> Option<window_fit::memory::Seen> {
    crate::wayland_session()
        .then(window_fit::memory::recall)
        .flatten()
}

/// The window size for `active` before the window exists: on the display
/// last seen, or the fallback monitor when none was.
fn opening_size(
    active: &ActiveViewer,
    seen: Option<window_fit::memory::Seen>,
) -> cosmic::iced::Size {
    let display = window_fit::Display {
        monitor: seen.map(|s| s.monitor),
        scale: seen.map_or(1.0, |s| s.scale),
    };
    content_size(active).map_or(window_fit::OPENING_WINDOW, |(content, chrome, _)| {
        window_fit::fitted_window(content, display, chrome)
    })
}

/// How often, and how many times, a window asks for a monitor the backend
/// cannot name yet (on Wayland, until the surface has entered an output).
const MONITOR_ASK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
const MONITOR_ASKS: u32 = 30;

#[derive(Clone, Debug)]
pub enum Message {
    None,
    AnimTick,
    Close,
    /// Esc: leaves full screen, else closes.
    Escape,
    /// F11: fills the screen with the preview, or goes back.
    FullScreen,
    /// Ctrl+=, Ctrl+- or Ctrl+0: the user's resize keys.
    WindowSizeKey(SizeKey),
    /// The pointer is over an overlay edge, at this point of the overlay.
    EdgeHover(cosmic::iced::Point),
    /// The pointer pressed an overlay edge or corner.
    EdgePressed(window_fit::Edge),
    /// The pointer moved during an overlay edge drag, to this point of the
    /// overlay surface.
    EdgeMoved(cosmic::iced::Point),
    /// The button came up, ending an overlay edge drag.
    EdgeReleased,
    /// Header-bar drag on a non-main (service) window; starts an
    /// interactive compositor move, mirroring the standalone template's
    /// `Action::Drag` wiring in libcosmic's `view_main`.
    WindowDrag(window::Id),
    Navigate(isize),
    /// A background image decode finished; the token names which load.
    ImageDecoded(PathBuf, load::CancelToken, Result<Decoded, String>),
    ImageZoom(f32),
    ImageFit,
    /// Zoom a drawing by this factor; it is re-rendered sharp.
    SvgZoom(f32),
    SvgFit,
    /// The window changed to this size; a drawing may need a render to match.
    WindowResized(window::Id, cosmic::iced::Size),
    /// A size the window reported, and whether it was maximized or full
    /// screen then.
    WindowHeld(cosmic::iced::Size, bool),
    /// A user resize's quiet time is over; `update` fits the file.
    QuietEnded,
    /// The compositor closed the measuring surface before it opened.
    MeasuringClosed(window::Id),
    /// The logical size of the monitor the window is on, when known.
    MonitorSize(Option<cosmic::iced::Size>),
    /// Ask again for the monitor the backend could not name.
    AskMonitor,
    /// A drawing render finished for this target box.
    SvgRendered(PathBuf, (u32, u32), Result<(u32, u32, Vec<u8>), String>),
    /// Orbit drag: the marquee from press point to cursor, or `None` once
    /// the button is released.
    MeshDrag(Option<Rectangle>),
    MeshZoom(f32),
    MeshReset,
    MeshWireframe,
    /// A window opened at this size; its display scale is asked for next.
    WindowOpened(window::Id, cosmic::iced::Size),
    /// The display's pixels per logical unit for the window, before the
    /// app's own scale.
    WindowScale(f32),
    /// A background archive listing finished; the token names which load.
    ArchiveListed(PathBuf, load::CancelToken, Result<archive::Listing, String>),
    /// A background mesh load finished; the token names which load.
    MeshParsed(PathBuf, load::CancelToken, Result<mesh::Prepared, String>),
    #[cfg(feature = "pdf")]
    PdfParsed(
        PathBuf,
        load::CancelToken,
        Result<(u32, u32, u32, Vec<u8>), String>,
    ),
    #[cfg(feature = "pdf")]
    PdfTurn(i32),
    #[cfg(feature = "pdf")]
    PdfZoom(f32),
    #[cfg(feature = "pdf")]
    PdfRendered(PathBuf, PdfRender, Result<pdf::Rendered, String>),
    /// The office viewer's built-in reader finished.
    OfficeLoaded(PathBuf, load::CancelToken, Result<office::Preview, String>),
    /// The page shape an office file declares, if any.
    OfficePage(PathBuf, load::CancelToken, Option<f32>),
    /// LibreOffice converted an office file: the PDF and its first page.
    #[cfg(feature = "pdf")]
    OfficeConverted(
        PathBuf,
        load::CancelToken,
        Result<(PathBuf, u32, u32, u32, Vec<u8>), String>,
    ),
    /// Show this sheet of the open spreadsheet.
    OfficeSheet(usize),
    /// Frame/position refresh while a media viewer is open.
    #[cfg(feature = "media")]
    MediaTick,
    #[cfg(feature = "media")]
    MediaToggle,
    /// Seek by this many seconds (negative = backwards).
    #[cfg(feature = "media")]
    MediaSeek(i64),
    /// Viewer-contextual character key (`+`/`=`/`-`/`f`/`r`/`w`), dispatched
    /// by `update` against the active viewer (key_message is a free fn
    /// without access to app state).
    ViewerKey(char),
    /// Opens the drawer, or closes it when it already shows this page.
    ToggleDrawer(Drawer),
    /// The header bar's menu button, or a press outside its menu.
    ToggleMenu,
    CloseMenu,
    OpenUrl(String),
    /// Ctrl+O, Open… or the start window's button: the file chooser.
    OpenDialog,
    /// Files chosen in the chooser or dropped on the start window.
    OpenPaths(Vec<PathBuf>),
    /// The quick preview switch.
    QuickSwitch(bool),
    /// Quick preview on another key than the default.
    QuickKey(String),
    /// The window came to the front.
    Focused,
    /// A method call or window event stepped through the dbus session
    /// state machine.
    DbusCmd(Cmd),
    /// The dbus service connected and owns its bus name; carries the
    /// emitter for Closed/Next/Prev signal emission.
    DbusConnected(SignalEmitter<'static>),
    /// The Closed signal was emitted after the last window closed; the
    /// service process may exit.
    DbusExit,
}

pub enum ActiveViewer {
    /// No file yet: the button that opens one, and the quick preview switch.
    Start,
    Anim {
        timeline: anim::FrameTimeline,
        idx: usize,
    },
    Image(image::State),
    /// A G-code file's embedded picture with the slicer's summary.
    Gcode(gcode::State),
    Svg(svg::State),
    /// A picture decoding off-thread, with the size its header promises
    /// for the picture shown, when it promises one.
    ImageLoading(PathBuf, load::LoadGuard, Option<image::Dimensions>),
    Mesh(mesh::State),
    /// The guard cancels the load when this state is replaced or dropped.
    MeshLoading(PathBuf, load::LoadGuard),
    Font(font::FontData),
    #[cfg(feature = "pdf")]
    Pdf {
        path: PathBuf,
        pages: u32,
        page: u32,
        scale: f32,
        /// How a scale-1.0 render fills the window.
        fit: pdf::Fit,
        /// Pixel dims of the current render; a zoomed page shows one to one
        /// with the screen's pixels.
        dims: image::Dimensions,
        /// The first page's whole size at scale 1.0, margins and all: the
        /// window takes its shape.
        page_size: image::Dimensions,
        loaded: Option<cosmic::widget::image::Handle>,
        loading: bool,
        /// The render last asked for, and whether it is still to come.
        requested: PdfRender,
        pending: bool,
    },
    #[cfg(feature = "pdf")]
    PdfLoading(PathBuf, load::LoadGuard),
    #[cfg(feature = "media")]
    Media(Box<media::Player>),
    Info(info::InfoData),
    Text(text::State),
    Table(table::Table),
    Archive(archive::Listing),
    /// The guard cancels the listing when this state is replaced or dropped.
    ArchiveLoading(PathBuf, load::LoadGuard),
    Office(Box<office::State>),
}

/// A decoded raster file: GIF frames with their timing, or a single still.
#[derive(Clone, Debug)]
pub enum Decoded {
    Anim(anim::FrameTimeline),
    /// A parsed SVG, rendered at the window's size once shown.
    Vector(svg::Doc),
    Still(::image::DynamicImage, image::Dimensions),
}

/// Decode a raster file, keeping every frame of an animated GIF. Shared by
/// the on-thread path and the off-thread path for large files.
fn decode_image(path: &Path, mime: &mime::Mime) -> Result<Decoded, String> {
    if svg::is_svg(mime, path) {
        return svg::load(path).map(Decoded::Vector);
    }
    let preview = if raw::is_raw(mime.essence_str(), path) {
        Some(raw::load(path))
    } else if jxl::is_jxl(mime.essence_str(), path) {
        Some(jxl::load(path))
    } else {
        None
    };
    if let Some(result) = preview {
        return result.map(|img| {
            let dims = image::Dimensions {
                width: img.width(),
                height: img.height(),
            };
            Decoded::Still(img, dims)
        });
    }
    if let Some(load) = anim::loader_for(mime.essence_str())
        && let Ok(timeline) = load(path)
    {
        return Ok(Decoded::Anim(timeline));
    }
    image::decode(path).map(|(img, dims)| Decoded::Still(img, dims))
}

/// The viewer for a decode result; failures fall back to the info card.
fn image_viewer(path: &Path, decoded: Result<Decoded, String>) -> ActiveViewer {
    match decoded {
        Ok(Decoded::Anim(timeline)) => ActiveViewer::Anim { timeline, idx: 0 },
        Ok(Decoded::Vector(doc)) => ActiveViewer::Svg(svg::State::new(doc)),
        Ok(Decoded::Still(img, dims)) => ActiveViewer::Image(image::State {
            handle: image::to_handle(&img),
            dims,
            zoom: image::Zoom::Fit,
        }),
        Err(reason) => ActiveViewer::Info(info::load_failed(path, reason)),
    }
}

/// What one render of a page is made for.
#[cfg(feature = "pdf")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfRender {
    page: u32,
    /// The zoom, 1.0 being the fit.
    scale: f32,
    fit: pdf::Fit,
    /// The pixels the page has on screen.
    area: (u32, u32),
}

/// The viewer for a PDF's first render, at one pixel per point; a failure
/// becomes the info card. The render that fills the window follows.
#[cfg(feature = "pdf")]
fn pdf_viewer(path: PathBuf, result: Result<(u32, u32, u32, Vec<u8>), String>) -> ActiveViewer {
    match result {
        Ok((pages, w, h, rgba)) => {
            let page_size = image::Dimensions {
                width: w,
                height: h,
            };
            ActiveViewer::Pdf {
                path,
                pages,
                page: 0,
                scale: 1.0,
                fit: pdf::Fit::Page,
                dims: page_size,
                page_size,
                loaded: Some(cosmic::widget::image::Handle::from_rgba(w, h, rgba)),
                loading: false,
                requested: PdfRender {
                    page: 0,
                    scale: 1.0,
                    fit: pdf::Fit::Page,
                    area: (0, 0),
                },
                pending: false,
            }
        }
        Err(reason) => ActiveViewer::Info(info::load_failed(&path, reason)),
    }
}

/// The logical size at which `dims` pixels show one to one.
#[cfg(feature = "pdf")]
fn logical(dims: image::Dimensions, px_per_unit: f32) -> image::Dimensions {
    image::Dimensions {
        width: (dims.width as f32 / px_per_unit).round() as u32,
        height: (dims.height as f32 / px_per_unit).round() as u32,
    }
}

/// The header bar's height at the desktop's density (libcosmic's
/// `header_bar`: 32 plus its vertical padding).
fn header_height() -> f32 {
    match cosmic::config::header_size() {
        cosmic::cosmic_theme::Density::Compact => 39.0,
        _ => 47.0,
    }
}

/// What a table needs beside its columns: its own padding, room for the
/// vertical scrollbar, and the window template's padding, without which a
/// table that fits scrolls sideways.
fn table_side_chrome() -> f32 {
    let spacing = cosmic::theme::spacing();
    2.0 * f32::from(spacing.space_xxs)
        + f32::from(spacing.space_s)
        + 2.0 * window_fit::TEMPLATE_PADDING
}

/// What the active viewer shows, the chrome around it in the window,
/// and whether that is the file's real size (`false`: a stand-in for
/// its kind while it loads). `None` when it has nothing to size by.
/// Cheap: it reads no files, so it can run after every message.
fn content_size(active: &ActiveViewer) -> Option<(ContentSize, Chrome, bool)> {
    use window_fit::measure;
    let spacing = cosmic::theme::spacing();
    let header = Chrome {
        width: 0.0,
        height: header_height(),
    };
    let below = |strip: f32| Chrome {
        width: header.width,
        height: header.height + strip,
    };
    // A default-size text line (iced's 1.4 line height at 14).
    let text_line = 14.0 * 1.4;
    let pixels = |handle: &cosmic::widget::image::Handle| match handle {
        cosmic::widget::image::Handle::Rgba { width, height, .. } => ContentSize::Pixels {
            width: *width,
            height: *height,
        },
        _ => ContentSize::Card,
    };
    let page_footer = below(text_line);
    let (content, chrome, known) = match active {
        ActiveViewer::Start => return None,
        ActiveViewer::Image(state) => (
            ContentSize::Pixels {
                width: state.dims.width,
                height: state.dims.height,
            },
            header,
            true,
        ),
        ActiveViewer::Anim { timeline, .. } => (pixels(timeline.frames.first()?), header, true),
        ActiveViewer::Gcode(state) => {
            let strip = if state.info.is_empty() {
                0.0
            } else {
                measure::BODY_LINE_HEIGHT + 2.0 * f32::from(spacing.space_xs)
            };
            (
                ContentSize::Pixels {
                    width: state.dims.width,
                    height: state.dims.height,
                },
                below(strip),
                true,
            )
        }
        ActiveViewer::Svg(state) => {
            let (w, h) = state.doc.size();
            (
                ContentSize::Logical(cosmic::iced::Size::new(w, h)),
                header,
                true,
            )
        }
        // A raster's header gives its size before it decodes; a RAW's does not.
        ActiveViewer::ImageLoading(_, _, promised) => match promised {
            Some(dims) => (
                ContentSize::Pixels {
                    width: dims.width,
                    height: dims.height,
                },
                header,
                true,
            ),
            None => (ContentSize::Card, header, false),
        },
        ActiveViewer::ArchiveLoading(..) => (ContentSize::Card, header, false),
        ActiveViewer::MeshLoading(..) => (ContentSize::Model, header, false),
        ActiveViewer::Mesh(_) => (ContentSize::Model, header, true),
        ActiveViewer::Font(_) | ActiveViewer::Archive(_) | ActiveViewer::Info(_) => {
            (ContentSize::Card, header, true)
        }
        #[cfg(feature = "pdf")]
        ActiveViewer::PdfLoading(..) => (
            ContentSize::Page {
                aspect: window_fit::LETTER_ASPECT,
            },
            page_footer,
            false,
        ),
        #[cfg(feature = "pdf")]
        // The whole page's shape, even when the width fit shows it with
        // its side margins trimmed.
        ActiveViewer::Pdf { page_size, .. } => (
            ContentSize::Page {
                aspect: page_size.width as f32 / page_size.height.max(1) as f32,
            },
            page_footer,
            true,
        ),
        #[cfg(feature = "media")]
        ActiveViewer::Media(player) => {
            let transport = text_line + 2.0 * f32::from(spacing.space_s);
            match &player.frame {
                Some(frame) => (
                    ContentSize::Pixels {
                        width: frame.width,
                        height: frame.height,
                    },
                    below(transport),
                    true,
                ),
                // Audio never has a frame; a video's first one is coming.
                None => (ContentSize::Card, header, player.audio_only),
            }
        }
        ActiveViewer::Text(state) => {
            let rendered = state.markdown.is_some() && !state.show_source;
            let columns = if rendered {
                window_fit::MARKDOWN_COLUMNS
            } else {
                window_fit::TEXT_COLUMNS
            };
            // Highlighted source is set in the monospace font at the
            // default line height; plain text and Markdown in body text.
            let line_height = if state.highlight.is_some() && !rendered {
                cosmic::iced::widget::text::LineHeight::default()
            } else {
                cosmic::iced::widget::text::LineHeight::Absolute(measure::BODY_LINE_HEIGHT.into())
            };
            let metrics = measure::metrics(cosmic::font::mono(), measure::BODY_SIZE, line_height);
            let notes = u32::from(state.note.is_some()) + u32::from(state.truncated);
            let pad = 2.0 * f32::from(spacing.space_xxs);
            (
                ContentSize::Text {
                    columns,
                    lines: text::screen_lines(&state.content, columns).saturating_add(notes),
                    metrics,
                },
                Chrome {
                    // Room for the scrollbar beside the longest line.
                    width: pad + f32::from(spacing.space_s),
                    height: header.height + pad,
                },
                true,
            )
        }
        ActiveViewer::Table(t) => {
            let options = table::Options {
                header: t.has_header,
                row_numbers: false,
            };
            let notes = table::notes(t).len() as f32;
            let pad = 2.0 * f32::from(spacing.space_xxs);
            (
                ContentSize::Table(table::grid_extent(&t.rows, options)),
                Chrome {
                    width: table_side_chrome(),
                    height: header.height
                        + pad
                        + f32::from(spacing.space_s)
                        + notes * (text_line + f32::from(spacing.space_s)),
                },
                true,
            )
        }
        ActiveViewer::Office(state) => office_content_size(state, header),
    };
    Some((content, chrome, known))
}

/// `content_size` for the office viewer: a page while LibreOffice
/// converts (its PDF replaces this viewer), otherwise what the built-in
/// reader shows.
fn office_content_size(state: &office::State, header: Chrome) -> (ContentSize, Chrome, bool) {
    let spacing = cosmic::theme::spacing();
    let page = ContentSize::Page {
        aspect: state
            .page
            .unwrap_or_else(|| office::page::assumed(state.kind)),
    };
    let page_known = state.page.is_some();
    if state.conversion == office::Conversion::Running {
        return (page, header, page_known);
    }
    match &state.shown {
        office::Shown::Loading => (ContentSize::Card, header, false),
        office::Shown::Sheets { book, current } => {
            let Some(sheet) = book.sheets.get(*current) else {
                return (ContentSize::Card, header, true);
            };
            let options = table::Options {
                header: office::sheet::has_header(&sheet.rows),
                row_numbers: true,
            };
            let tabs = if book.sheets.len() > 1 || book.more_sheets > 0 {
                // A row of standard buttons.
                32.0 + f32::from(spacing.space_xxs)
            } else {
                0.0
            };
            let pad = 2.0 * f32::from(spacing.space_xxs);
            (
                ContentSize::Table(table::grid_extent(&sheet.rows, options)),
                Chrome {
                    width: table_side_chrome(),
                    height: header.height + pad + tabs + f32::from(spacing.space_s) * 2.0,
                },
                true,
            )
        }
        office::Shown::Document(_) => (page, header, page_known),
        office::Shown::Picture(cosmic::widget::image::Handle::Rgba { width, height, .. }) => (
            ContentSize::Pixels {
                width: *width,
                height: *height,
            },
            header,
            true,
        ),
        office::Shown::Picture(_) | office::Shown::Failed(_) => (ContentSize::Card, header, true),
    }
}

fn build_registry() -> Registry {
    let mut viewers = registry::Registry::new();
    // Mesh first: file managers often sniff ASCII STL as text/plain, so the
    // .stl extension claim must rank before generic viewers.
    viewers.register(Box::new(mesh::MeshViewer));
    // Office packages are zips: claimed ahead of anything that lists or
    // sniffs archives.
    viewers.register(Box::new(office::OfficeViewer));
    viewers.register(Box::new(gcode::GcodeViewer));
    #[cfg(feature = "media")]
    viewers.register(Box::new(media::MediaViewer));
    #[cfg(feature = "pdf")]
    viewers.register(Box::new(pdf::PdfViewer));
    viewers.register(Box::new(svg::SvgViewer));
    viewers.register(Box::new(raw::RawViewer));
    viewers.register(Box::new(image::ImageViewer));
    viewers.register(Box::new(font::FontViewer));
    viewers.register(Box::new(archive::ArchiveViewer));
    viewers.register(Box::new(table::TableViewer));
    viewers.register(Box::new(markdown::MarkdownViewer));
    viewers.register(Box::new(text::TextViewer));
    viewers.register(Box::new(info::InfoViewer));
    viewers
}

/// A picture to decode off-thread, read by the `kind` viewer.
fn image_loading(path: &Path, kind: &str) -> ActiveViewer {
    let header = image::header_promises_shown_size(kind)
        .then(|| image::header_dimensions(path))
        .flatten();
    ActiveViewer::ImageLoading(path.to_path_buf(), Default::default(), header)
}

fn choose(path: &Path, registry: &Registry) -> ActiveViewer {
    if matches!(path.try_exists(), Ok(false)) {
        return ActiveViewer::Info(info::gather(path));
    }
    let mime = crate::filetype::detect(path);
    match registry.select(&mime, path).map(|(id, _)| id) {
        Some("image") => {
            // HEIC/HEIF: decode via system libheif first (`heic` feature);
            // files are small enough to stay on the static path (no async
            // threshold). Decode failure falls back to the info card.
            #[cfg(feature = "heic")]
            if image::is_heif_family(&mime) {
                return match image::decode_heic(path) {
                    Ok((img, dims)) => ActiveViewer::Image(image::State {
                        handle: image::to_handle(&img),
                        dims,
                        zoom: image::Zoom::Fit,
                    }),
                    Err(reason) => ActiveViewer::Info(info::load_failed(path, reason)),
                };
            }
            let len = path.metadata().map(|m| m.len()).unwrap_or(0);
            if len > image::DECODE_ASYNC_ABOVE || jxl::is_jxl(mime.essence_str(), path) {
                return image_loading(path, "image");
            }
            image_viewer(path, decode_image(path, &mime))
        }
        Some(kind @ ("svg" | "raw")) => image_loading(path, kind),
        Some("mesh") => {
            let len = path.metadata().map(|m| m.len()).unwrap_or(0);
            if mesh::loader::prefers_async(path, len) {
                return ActiveViewer::MeshLoading(path.to_path_buf(), Default::default());
            }
            match mesh::loader::load_noted(path) {
                Ok(l) => ActiveViewer::Mesh(mesh::State::from_prepared(mesh::Prepared::new(l))),
                Err(reason) => ActiveViewer::Info(info::load_failed(path, reason)),
            }
        }
        Some("gcode") => match gcode::load(path) {
            Ok(gcode::Loaded::Picture(state)) => ActiveViewer::Gcode(state),
            Ok(gcode::Loaded::Text(state)) => ActiveViewer::Text(state),
            Err(reason) => ActiveViewer::Info(info::load_failed(path, reason)),
        },
        Some("font") => match font::load(path) {
            Ok(data) => ActiveViewer::Font(data),
            Err(reason) => ActiveViewer::Info(info::load_failed(path, reason)),
        },
        #[cfg(feature = "pdf")]
        Some("pdf") => ActiveViewer::PdfLoading(path.to_path_buf(), Default::default()),
        #[cfg(feature = "media")]
        Some("media") => match media::Player::open(path) {
            Ok(mut player) => {
                player.audio_only = mime.type_() == mime::AUDIO;
                ActiveViewer::Media(Box::new(player))
            }
            Err(reason) => ActiveViewer::Info(info::load_failed(path, reason)),
        },
        Some("office") => match office::Kind::of(mime.essence_str(), path) {
            Some(kind) => {
                ActiveViewer::Office(Box::new(office::State::new(path, kind, office_converter())))
            }
            None => ActiveViewer::Info(info::load(path)),
        },
        Some("archive") => match archive::kind_of(path) {
            Some(_) => ActiveViewer::ArchiveLoading(path.to_path_buf(), Default::default()),
            None => ActiveViewer::Info(info::load(path)),
        },
        Some("table") => match text::load(path) {
            Ok(text::TextLoad::Loaded(content)) => {
                ActiveViewer::Table(table::parse(&content, text::exceeds_read_cap(path)))
            }
            _ => ActiveViewer::Info(info::load(path)),
        },
        Some("text" | "markdown") => match text::load(path) {
            Ok(text::TextLoad::Loaded(content)) => ActiveViewer::Text(text::State::new(
                content,
                text::exceeds_read_cap(path),
                path,
            )),
            _ => ActiveViewer::Info(info::load(path)),
        },
        _ => ActiveViewer::Info(info::load(path)),
    }
}

/// Replaces the active viewer with a blank card, dropping it first: a media
/// player stops its pipeline on drop, so nothing keeps playing.
fn release_viewer(active: &mut ActiveViewer) {
    *active = ActiveViewer::Info(info::InfoData::default());
}

/// Ends the process once a killed document conversion has cleaned up.
fn end_process() -> ! {
    crate::viewers::office::convert::wait_idle(std::time::Duration::from_secs(1));
    std::process::exit(0)
}

/// Refreshes an open media viewer; a playback failure (undecodable file,
/// missing codec plugin) replaces it with an info card carrying the reason.
#[cfg(feature = "media")]
fn poll_media(active: &mut ActiveViewer, path: &Path) {
    if let ActiveViewer::Media(player) = active
        && let Err(reason) = player.poll()
    {
        *active = ActiveViewer::Info(info::load_failed(path, reason));
    }
}

/// Swaps in the viewer for `path`. The old viewer is released before the new
/// one is built so two media files never play at once.
fn switch_viewer(active: &mut ActiveViewer, path: &Path, registry: &Registry) {
    replace_viewer(active, || choose(path, registry));
}

/// Releases the active viewer, then builds its replacement with `open`.
fn replace_viewer(active: &mut ActiveViewer, open: impl FnOnce() -> ActiveViewer) {
    release_viewer(active);
    *active = open();
}

fn decode_job(path: PathBuf, load: load::CancelToken) -> Message {
    let mime = crate::filetype::detect(&path);
    let decoded = decode_image(&path, &mime);
    Message::ImageDecoded(path, load, decoded)
}

fn decode_async(path: PathBuf, load: load::CancelToken) -> Task<Message> {
    cosmic::task::future(async move { decode_job(path, load) })
}

/// Whether a finished background load is the one the viewer is waiting on:
/// `path` is the file shown, the viewer is still loading it, and `load` was
/// issued by that loading state's own guard. A result for another file, or
/// from an earlier visit to this one, is stale.
fn awaits(
    active: &ActiveViewer,
    current: Option<&Path>,
    path: &Path,
    load: &load::CancelToken,
) -> bool {
    let (loading, guard) = match active {
        ActiveViewer::ImageLoading(p, g, _)
        | ActiveViewer::MeshLoading(p, g)
        | ActiveViewer::ArchiveLoading(p, g) => (p, g),
        #[cfg(feature = "pdf")]
        ActiveViewer::PdfLoading(p, g) => (p, g),
        _ => return false,
    };
    current == Some(path) && loading == path && guard.issued(load)
}

/// Shows a finished background mesh load if the viewer awaits it.
fn apply_mesh_parsed(
    active: &mut ActiveViewer,
    current: Option<&Path>,
    path: &Path,
    load: &load::CancelToken,
    result: Result<mesh::Prepared, String>,
) {
    if !awaits(active, current, path, load) {
        return;
    }
    *active = match result {
        Ok(p) => ActiveViewer::Mesh(mesh::State::from_prepared(p)),
        Err(reason) => ActiveViewer::Info(info::load_failed(path, reason)),
    };
}

/// The mesh frame for a view `size` logical units big on a display with
/// `scale` pixels per unit.
fn mesh_frame(
    state: &mesh::State,
    size: cosmic::iced::Size,
    scale: f32,
) -> cosmic::widget::image::Handle {
    state.render((size.width.max(1.0), size.height.max(1.0)), scale)
}

fn list_archive_async(path: PathBuf, cancel: load::CancelToken) -> Task<Message> {
    cosmic::task::future(async move {
        let listing = match archive::kind_of(&path) {
            Some(kind) => archive::list(&path, kind),
            None => Err("not an archive".to_string()),
        };
        Message::ArchiveListed(path, cancel, listing)
    })
}

fn parse_async(path: PathBuf, cancel: load::CancelToken) -> Task<Message> {
    cosmic::task::future(async move {
        let parsed = mesh::loader::load_cancellable(&path, &cancel).map(mesh::Prepared::new);
        if parsed.is_err()
            && let Ok(img) = mesh::threemf_loader::picture_for(&path)
        {
            let dims = image::Dimensions {
                width: img.width(),
                height: img.height(),
            };
            return Message::ImageDecoded(path, cancel, Ok(Decoded::Still(img, dims)));
        }
        Message::MeshParsed(path, cancel, parsed)
    })
}

/// Initial PDF load: page count plus the first render (page 0, scale 1.0).
#[cfg(feature = "pdf")]
fn pdf_parse_async(path: PathBuf, load: load::CancelToken) -> Task<Message> {
    cosmic::task::future(async move {
        let parsed = pdf::page_count(&path).and_then(|pages| {
            pdf::render_page(&path, 0, 1.0).map(|(w, h, rgba)| (pages, w, h, rgba))
        });
        Message::PdfParsed(path, load, parsed)
    })
}

/// Scrolls a page shown fit to width back to its top.
#[cfg(feature = "pdf")]
fn scroll_pdf_to_top() -> Task<Message> {
    cosmic::iced::widget::scrollable::snap_to(
        pdf_scroll_id(),
        cosmic::iced::widget::scrollable::RelativeOffset {
            x: None,
            y: Some(0.0),
        },
    )
}

/// Renders a page for the window; tagged with what it was made for so stale
/// results can be discarded (same pattern as ImageDecoded).
#[cfg(feature = "pdf")]
fn pdf_render_async(path: PathBuf, wanted: PdfRender) -> Task<Message> {
    off_thread(move || {
        let rendered =
            pdf::render_filling(&path, wanted.page, wanted.area, wanted.fit, wanted.scale);
        Message::PdfRendered(path, wanted, rendered)
    })
}

/// Whether two areas differ by more than a render can be stretched over
/// without showing it.
#[cfg(feature = "pdf")]
fn area_differs(a: (u32, u32), b: (u32, u32)) -> bool {
    let differs = |a: u32, b: u32| a.abs_diff(b) * 50 > b;
    differs(a.0, b.0) || differs(a.1, b.1)
}

/// LibreOffice, when this build can show its output and it is installed.
fn office_converter() -> Option<office::convert::Converter> {
    if cfg!(feature = "pdf") {
        office::convert::Converter::detect()
    } else {
        None
    }
}

/// Runs `job` on its own thread, so a slow reader or a 30 s conversion never
/// holds an executor thread.
fn off_thread(job: impl FnOnce() -> Message + Send + 'static) -> Task<Message> {
    cosmic::task::future(async move {
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(job());
        });
        rx.await.unwrap_or(Message::None)
    })
}

/// `job`'s result, with a panic inside a format library as an error.
fn no_panic<T>(job: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
        .unwrap_or_else(|_| Err("the file could not be read".to_string()))
}

/// The office viewer's background jobs: its built-in reader, and the
/// LibreOffice conversion when there is one.
fn office_tasks(state: &office::State) -> Task<Message> {
    let (path, kind, token) = (state.path.clone(), state.kind, state.guard.token());
    let read = {
        let (path, token) = (path.clone(), token.clone());
        off_thread(move || {
            let result = no_panic(|| office::load(&path, kind, &token));
            Message::OfficeLoaded(path, token, result)
        })
    };
    let page = if kind.declares_page() {
        let (path, token) = (path.clone(), token.clone());
        off_thread(move || {
            let budget = office::package::Budget::new(token.clone(), office::page::READ_LIMIT);
            let declared = no_panic(|| Ok(office::page::declared(&path, kind, &budget)));
            Message::OfficePage(path, token, declared.ok().flatten())
        })
    } else {
        Task::none()
    };
    let read = Task::batch([page, read]);
    #[cfg(feature = "pdf")]
    if let Some(converter) = state.converter.clone() {
        let killer = state.killer.0.clone();
        let convert = off_thread(move || {
            let result = no_panic(|| {
                let pdf = converter.convert(&path, &token, &killer)?;
                let pages = pdf::page_count(&pdf)?;
                let (w, h, rgba) = pdf::render_page(&pdf, 0, 1.0)?;
                Ok((pdf, pages, w, h, rgba))
            });
            Message::OfficeConverted(path, token, result)
        });
        return Task::batch([read, convert]);
    }
    read
}

/// The office state waiting on a job for `path` issued with `token`.
fn awaiting_office<'a>(
    active: &'a mut ActiveViewer,
    current: Option<&Path>,
    path: &Path,
    token: &load::CancelToken,
) -> Option<&'a mut office::State> {
    match active {
        ActiveViewer::Office(state) if current == Some(path) && state.awaits(path, token) => {
            Some(state)
        }
        _ => None,
    }
}

/// Replaces an office view that has nothing left to show with the info
/// card carrying the reason.
fn settle_office(active: &mut ActiveViewer) {
    if let ActiveViewer::Office(state) = active
        && let Some(reason) = state.give_up()
    {
        let path = state.path.clone();
        *active = ActiveViewer::Info(info::load_failed(&path, reason));
    }
}

fn file_name_or(path: &Path, fallback: &str) -> String {
    path.file_name().map_or_else(
        || fallback.to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Window title for the given path: the file name, or the app name when
/// no file is loaded. Used for both the standalone window title and the
/// service window's CSD header bar.
fn window_title(path: Option<&Path>) -> String {
    path.map_or_else(|| about::NAME.to_string(), |p| file_name_or(p, about::NAME))
}

fn key_message(event: Event, status: Status, _window: window::Id) -> Option<Message> {
    let Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        physical_key,
        modifiers,
        ..
    }) = event
    else {
        return None;
    };
    if !matches!(status, Status::Ignored) {
        return None;
    }
    let action = shortcuts::lookup(key.as_ref(), physical_key, modifiers)?;
    Some(match action {
        Action::Close => Message::Close,
        Action::Escape => Message::Escape,
        Action::FullScreen => Message::FullScreen,
        Action::Navigate(offset) => Message::Navigate(offset),
        Action::Size(key) => Message::WindowSizeKey(key),
        Action::Viewer(c) => Message::ViewerKey(c),
        #[cfg(feature = "media")]
        Action::MediaToggle => Message::MediaToggle,
        #[cfg(feature = "media")]
        Action::MediaSeek(secs) => Message::MediaSeek(secs),
        Action::Shortcuts => Message::ToggleDrawer(Drawer::Shortcuts),
        Action::Open => Message::OpenDialog,
    })
}

/// The pointer shape over an edge or corner.
fn edge_cursor(edge: window_fit::Edge) -> cosmic::iced::mouse::Interaction {
    use cosmic::iced::mouse::Interaction;
    use window_fit::Edge;
    match edge {
        Edge::Left | Edge::Right => Interaction::ResizingHorizontally,
        Edge::Top | Edge::Bottom => Interaction::ResizingVertically,
        Edge::TopLeft | Edge::BottomRight => Interaction::ResizingDiagonallyDown,
        Edge::TopRight | Edge::BottomLeft => Interaction::ResizingDiagonallyUp,
    }
}

/// `window` with a grab band along each edge of an overlay of `size`, and
/// a larger one at each corner, laid over it.
fn overlay_edges(window: Element<'_, Message>, size: cosmic::iced::Size) -> Element<'_, Message> {
    use window_fit::Edge;
    let corner = 2.0 * EDGE_BAND;
    let bands = [
        (Edge::Top, Length::Fill, Length::Fixed(EDGE_BAND)),
        (Edge::Bottom, Length::Fill, Length::Fixed(EDGE_BAND)),
        (Edge::Left, Length::Fixed(EDGE_BAND), Length::Fill),
        (Edge::Right, Length::Fixed(EDGE_BAND), Length::Fill),
        (Edge::TopLeft, Length::Fixed(corner), Length::Fixed(corner)),
        (Edge::TopRight, Length::Fixed(corner), Length::Fixed(corner)),
        (
            Edge::BottomLeft,
            Length::Fixed(corner),
            Length::Fixed(corner),
        ),
        (
            Edge::BottomRight,
            Length::Fixed(corner),
            Length::Fixed(corner),
        ),
    ];
    let mut layers = cosmic::iced::widget::Stack::with_capacity(1 + bands.len()).push(window);
    for (edge, width, height) in bands {
        // The band's top-left corner in the overlay, for its pointer
        // positions, which are the band's own.
        let right = |w: f32| size.width - w;
        let bottom = |h: f32| size.height - h;
        let origin = match edge {
            Edge::Top | Edge::Left | Edge::TopLeft => (0.0, 0.0),
            Edge::Bottom => (0.0, bottom(EDGE_BAND)),
            Edge::Right => (right(EDGE_BAND), 0.0),
            Edge::TopRight => (right(corner), 0.0),
            Edge::BottomLeft => (0.0, bottom(corner)),
            Edge::BottomRight => (right(corner), bottom(corner)),
        };
        let (align_x, align_y) = match edge {
            Edge::Top | Edge::TopLeft => (Horizontal::Left, Vertical::Top),
            Edge::Bottom | Edge::BottomLeft => (Horizontal::Left, Vertical::Bottom),
            Edge::Left => (Horizontal::Left, Vertical::Top),
            Edge::Right | Edge::TopRight => (Horizontal::Right, Vertical::Top),
            Edge::BottomRight => (Horizontal::Right, Vertical::Bottom),
        };
        let band = widget::mouse_area(widget::Space::new().width(width).height(height))
            .interaction(edge_cursor(edge))
            .on_move(move |p| {
                Message::EdgeHover(cosmic::iced::Point::new(origin.0 + p.x, origin.1 + p.y))
            })
            .on_press(Message::EdgePressed(edge));
        layers = layers.push(
            widget::container(band)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(align_x)
                .align_y(align_y),
        );
    }
    layers.into()
}

/// Pointer events of an overlay edge drag: where the pointer went, and the
/// button coming up.
fn edge_drag_message(event: Event, _status: Status, _id: window::Id) -> Option<Message> {
    match event {
        Event::Mouse(cosmic::iced::mouse::Event::CursorMoved { position }) => {
            Some(Message::EdgeMoved(position))
        }
        Event::Mouse(cosmic::iced::mouse::Event::ButtonReleased(
            cosmic::iced::mouse::Button::Left,
        )) => Some(Message::EdgeReleased),
        _ => None,
    }
}

/// Window events the mesh view's pixel size depends on.
fn window_message(event: Event, _status: Status, id: window::Id) -> Option<Message> {
    match event {
        Event::Window(window::Event::Opened { size, .. }) => Some(Message::WindowOpened(id, size)),
        Event::Window(window::Event::Rescaled(scale)) => Some(Message::WindowScale(scale)),
        Event::Window(window::Event::Resized(size)) => Some(Message::WindowResized(id, size)),
        Event::Window(window::Event::Focused) => Some(Message::Focused),
        // X11 reports a drop here; Wayland through the start window's own
        // drop target.
        Event::Window(window::Event::FileDropped(paths)) => Some(Message::OpenPaths(paths)),
        _ => None,
    }
}

pub struct App {
    core: cosmic::app::Core,
    active: ActiveViewer,
    path: Option<PathBuf>,
    registry: Registry,
    /// Logical window size, updated via on_window_resize; sized to the
    /// default window until the first resize event arrives.
    viewport: (f32, f32),
    /// Orbit-drag cursor tracker for the active mesh gesture; reset on drag
    /// end and whenever the active viewer is switched away mid-gesture.
    drag: DragTracker,
    /// `--quick-preview` window: serves the quick preview close call.
    quick_preview: bool,
    /// Service mode state: uri currently shown (None = no preview).
    dbus_service: bool,
    dbus_session: dbus::Session,
    dbus_emitter: Option<SignalEmitter<'static>>,
    /// Window opened on the first `ShowFile`; cleared when it closes.
    dbus_window: Option<window::Id>,
    /// Whose window resizes were whose, and whether the file on show may
    /// still size the window.
    fit: window_fit::Tracker,
    /// The window exists and takes size requests.
    window_ready: bool,
    /// No file has sized the window yet, so a loading file may give it its
    /// kind's stand-in size rather than leave it at the opening size.
    fresh_window: bool,
    /// The window's monitor and display scale (pixels per logical unit, a
    /// 125% output gives 1.25, not counting the app's own scale; meshes
    /// render at physical pixels): the backend's report, or what the last
    /// run saw until it reports.
    screen: window_fit::Screen,
    /// Monitor queries left before a window whose monitor the backend
    /// cannot name gives up asking.
    monitor_asks_left: u32,
    /// The monitor and scale remembered on disk, rewritten when they change.
    seen: Option<window_fit::memory::Seen>,
    /// The size the current window was created at.
    created: cosmic::iced::Size,
    /// A new window's monitor size was asked for and has not been answered:
    /// its first file waits for it rather than resize twice.
    awaiting_monitor: bool,
    /// The service window is a layer-shell overlay (see [`crate::overlay`]).
    overlay: bool,
    /// The overlay's measuring surface, while it is open.
    measuring: Option<window::Id>,
    /// The window's size as last reported (or as created).
    window_size: cosmic::iced::Size,
    /// How much larger than fitted the user wants windows, from their last
    /// resize; each file opens at its fitted size times this.
    user_scale: f32,
    /// The file on show's fitted size, before the user's scale.
    fitted: Option<cosmic::iced::Size>,
    /// Where the pointer last was over an overlay edge.
    edge_hover: Option<cosmic::iced::Point>,
    /// The overlay edge drag under way.
    edge_drag: Option<EdgeDrag>,
    /// Full screen, with the size to go back to.
    full_screen: Option<cosmic::iced::Size>,
    /// Leaving full screen, until the window is back at this size.
    restoring: Option<cosmic::iced::Size>,
    /// The window's size in full screen, as reported.
    full_screen_size: Option<cosmic::iced::Size>,
    /// A size the user gave the window, and whether they dragged it there,
    /// until the window's maximized and full-screen state is known.
    user_resize: Option<(cosmic::iced::Size, bool)>,
    scale_source: window_fit::ScaleSource,
    /// When the wake-up after a user resize's quiet time is due.
    quiet_wake: Option<std::time::Instant>,
    /// The page the context drawer shows, while it is open.
    drawer: Option<Drawer>,
    /// The header bar's menu is open.
    menu_open: bool,
    about: cosmic::widget::about::About,
    /// The quick preview switch, on COSMIC with an install that can have one.
    quick_switch: Option<Switch>,
}

/// An overlay edge drag. The overlay is spread over the free area for the
/// drag and draws the window at `size`, centered, inside it.
#[derive(Clone, Copy, Debug)]
struct EdgeDrag {
    drag: window_fit::Drag,
    /// The window's size as the drag has it.
    size: cosmic::iced::Size,
    /// The overlay surface's size as last reported.
    surface: cosmic::iced::Size,
    /// The free area the window may grow to.
    room: cosmic::iced::Size,
}

/// How far into the overlay its edges can be grabbed, in logical units;
/// corners take twice that along each side.
const EDGE_BAND: f32 = 6.0;

fn image_scroll_id() -> cosmic::iced::widget::Id {
    cosmic::iced::widget::Id::new("image-zoom")
}

/// The text and font viewers' scrollable. iced keeps a scrollable's offset
/// across a widget-tree rebuild, so every file switch snaps it back to the
/// top; otherwise the next file opens wherever the last one was scrolled.
fn content_scroll_id() -> cosmic::iced::widget::Id {
    cosmic::iced::widget::Id::new("content-scroll")
}

/// Backing class for the on-demand service window: the opaque theme
/// background, mirroring what `Container::WindowBackground` paints but
/// ignoring the theme's transparency flag. With the user's frosted
/// window-transparency setting on, `WindowBackground` resolves to the
/// theme's near-alpha-0 `transparent_background` base — a color libcosmic
/// expects the compositor to back with blur, but `enable_blur` only ever
/// targets the main window (libcosmic src/app/cosmic.rs:1531-1540), which
/// this daemon-mode process does not have. The CPU-rendered ARGB surface
/// (softbuffer attaches Argb8888 buffers) would then show the desktop
/// through everything the preview does not cover, so the service window
/// forces the opaque base instead.
fn service_window_backing() -> cosmic::theme::Container<'static> {
    cosmic::theme::Container::custom(|theme: &cosmic::theme::Theme| {
        let cosmic = theme.cosmic();
        let window_corner_radius = cosmic.radius_s().map(|x| if x < 4.0 { x } else { x + 4.0 });
        cosmic::iced::widget::container::Style {
            icon_color: Some(cosmic::iced::Color::from(cosmic.background(false).on)),
            text_color: Some(cosmic::iced::Color::from(cosmic.background(false).on)),
            background: Some(cosmic::iced::Background::Color(
                cosmic.background(false).base.into(),
            )),
            border: cosmic::iced::Border {
                radius: [
                    cosmic.corner_radii.radius_0[0],
                    cosmic.corner_radii.radius_0[1],
                    window_corner_radius[2],
                    window_corner_radius[3],
                ]
                .into(),
                ..Default::default()
            },
            shadow: cosmic::iced::Shadow::default(),
            snap: true,
        }
    })
}

/// Settings for the on-demand service window; mirrors the standalone
/// window (size/limits, CSD decorations) from `main`. Transparency is
/// off: on X11 it forces a depth-32 visual that the CPU renderer's
/// softbuffer backend cannot target.
fn dbus_window_settings(size: cosmic::iced::Size) -> window::Settings {
    let mut settings = window::Settings {
        size,
        min_size: Some(window_fit::MIN_WINDOW),
        max_size: Some(window_fit::MAX_WINDOW),
        decorations: false,
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        settings.platform_specific.application_id = crate::APP_ID.to_string();
    }
    settings
}

#[cfg(feature = "pdf")]
fn pdf_scroll_id() -> cosmic::iced::widget::Id {
    cosmic::iced::widget::Id::new("pdf-zoom")
}

impl Application for App {
    type Executor = executor::Default;
    type Flags = Flags;
    type Message = Message;
    const APP_ID: &'static str = crate::APP_ID;

    fn core(&self) -> &cosmic::app::Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut cosmic::app::Core {
        &mut self.core
    }

    fn init(core: cosmic::app::Core, flags: Flags) -> (Self, Task<Message>) {
        let Opening {
            path,
            registry,
            active,
            size: created,
        } = flags.opening;
        let seen = remembered_display();
        let mut app = Self {
            core,
            active,
            path: path.clone(),
            registry,
            viewport: (created.width, created.height),
            drag: DragTracker::default(),
            quick_preview: flags.quick_preview,
            dbus_service: flags.dbus_service,
            dbus_session: dbus::Session::default(),
            dbus_emitter: None,
            dbus_window: None,
            fit: window_fit::Tracker::default(),
            window_ready: false,
            fresh_window: true,
            screen: window_fit::Screen::new(seen),
            monitor_asks_left: 0,
            seen,
            created,
            awaiting_monitor: false,
            overlay: false,
            measuring: None,
            window_size: created,
            user_scale: 1.0,
            fitted: None,
            edge_hover: None,
            edge_drag: None,
            full_screen: None,
            restoring: None,
            full_screen_size: None,
            user_resize: None,
            scale_source: window_fit::ScaleSource::default(),
            quiet_wake: None,
            drawer: None,
            menu_open: false,
            about: about::about(),
            quick_switch: quick_switch::from_env(),
        };
        app.fit.file_shown();
        // Service mode starts windowless: the preview window is created on
        // the first ShowFile, so there is no title to set yet.
        let title_task = if app.dbus_service {
            Task::none()
        } else {
            let title = window_title(path.as_deref());
            let id = app.core.main_window_id().unwrap_or(window::Id::RESERVED);
            app.set_header_title(title.clone());
            app.set_window_title(title, id)
        };
        let task = app.viewer_load_task();
        (app, Task::batch([task, title_task]))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        let task = Task::batch([task, self.fit_task()]);
        // Whatever changed the page, the zoom or the room for it.
        #[cfg(feature = "pdf")]
        let task = Task::batch([task, self.pdf_refresh()]);
        task
    }

    fn header_end(&self) -> Vec<Element<'_, Message>> {
        vec![about::menu_button(
            self.menu_open,
            !self.dbus_service,
            self.quick_switch.as_ref(),
        )]
    }

    fn context_drawer(&self) -> Option<ContextDrawer<'_, Message>> {
        let drawer = self.drawer?;
        Some(
            cosmic::app::context_drawer::context_drawer(
                about::page(drawer, &self.about),
                Message::ToggleDrawer(drawer),
            )
            .title(drawer.title()),
        )
    }

    fn subscription(&self) -> cosmic::iced::Subscription<Self::Message> {
        let mut subs = vec![
            event::listen_with(key_message),
            event::listen_with(window_message),
        ];
        if let ActiveViewer::Anim { timeline, idx } = &self.active {
            let delay = timeline.delays[*idx];
            let delay = if delay.is_zero() {
                std::time::Duration::from_millis(100)
            } else {
                delay
            };
            subs.push(cosmic::iced::time::every(delay).map(|_| Message::AnimTick));
        }
        #[cfg(feature = "media")]
        if let ActiveViewer::Media(_) = &self.active {
            subs.push(
                cosmic::iced::time::every(std::time::Duration::from_millis(33))
                    .map(|_| Message::MediaTick),
            );
        }
        if self.dbus_service {
            subs.push(crate::dbus::subscription());
        }
        if self.edge_drag.is_some() {
            subs.push(event::listen_with(edge_drag_message));
        }
        if self.quick_preview {
            subs.push(crate::quick_preview::toggle::subscription());
        }
        cosmic::iced::Subscription::batch(subs)
    }

    fn on_app_exit(&mut self) -> Option<Message> {
        (!self.dbus_service).then_some(Message::Close)
    }

    /// Route window-close events: service mode steps `WindowClosed` (which
    /// emits `Closed` and exits the process); standalone ends through
    /// `Message::Close`.
    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        if self.measuring == Some(id) {
            return Some(Message::MeasuringClosed(id));
        }
        if self.dbus_service {
            return (self.dbus_window == Some(id)).then(|| Message::DbusCmd(Cmd::WindowClosed));
        }
        (self.core.main_window_id() == Some(id)).then_some(Message::Close)
    }

    fn on_window_resize(&mut self, id: window::Id, width: f32, height: f32) {
        if self.measuring == Some(id) {
            return;
        }
        let size = cosmic::iced::Size::new(width, height);
        if let Some(drag) = &mut self.edge_drag {
            // The overlay is spread for the drag; the window is drawn inside.
            drag.surface = size;
            crate::trace("window", &format!("spread {width}x{height}"));
            return;
        }
        self.set_viewport(size);
        if self.full_screen.is_some() {
            crate::trace("window", &format!("full screen {width}x{height}"));
            self.full_screen_size = Some(size);
            return;
        }
        if self.restoring.is_some() {
            // `restored` settles it.
            return;
        }
        self.window_size = size;
        let origin = self.fit.observed(size, std::time::Instant::now());
        if origin == window_fit::Origin::User {
            // Only the Wayland backend can tell a drag from a maximize or
            // tile; on X11, `held_task` rules out the maximize.
            let dragged = !crate::wayland_session() || winit_wayland::user_sized();
            self.user_resize = Some((size, dragged));
        }
        crate::trace(
            "window",
            &format!(
                "resized {width}x{height} ({origin:?}, scale {:.3})",
                self.user_scale
            ),
        );
    }

    fn view(&self) -> Element<'_, Message> {
        match &self.active {
            ActiveViewer::Start => start::view(self.quick_switch.as_ref()),
            ActiveViewer::Anim { timeline, idx } => self.view_anim(timeline, *idx),
            ActiveViewer::Image(state) => self.view_image(state),
            ActiveViewer::Gcode(state) => self.view_gcode(state),
            ActiveViewer::Svg(state) => self.view_svg(state),
            ActiveViewer::ImageLoading(..) => self.view_image_loading(),
            ActiveViewer::Mesh(state) => self.view_mesh(state),
            ActiveViewer::MeshLoading(..) => self.view_image_loading(),
            ActiveViewer::Font(data) => self.view_font(data),
            #[cfg(feature = "pdf")]
            ActiveViewer::Pdf {
                pages,
                page,
                scale,
                fit,
                dims,
                loaded,
                loading,
                ..
            } => self.view_pdf(
                *pages,
                *page,
                ((*scale - 1.0).abs() <= f32::EPSILON).then_some(*fit),
                logical(*dims, self.px_per_unit()),
                loaded,
                *loading,
            ),
            #[cfg(feature = "pdf")]
            ActiveViewer::PdfLoading(..) => self.view_image_loading(),
            #[cfg(feature = "media")]
            ActiveViewer::Media(player) => self.view_media(player),
            ActiveViewer::Info(data) => self.view_info(data),
            ActiveViewer::Text(state) => self.view_text(state),
            ActiveViewer::Office(state) => office::view::view(state, Message::OfficeSheet),
            ActiveViewer::Table(t) => table::view(t, content_scroll_id()),
            ActiveViewer::Archive(l) => archive::view(l, content_scroll_id()),
            ActiveViewer::ArchiveLoading(..) => self.view_image_loading(),
        }
    }

    /// The on-demand service window is not the main window, so it does not
    /// get the main-window template: give it the same CSD header bar the
    /// multi-window libcosmic example uses, plus the title and drag wiring
    /// the standalone template gets from `view_main` (header drag →
    /// interactive move via `window::drag(id)`, valid for any live window
    /// id; the standalone's `Action::Drag` resolves `None` to the MAIN
    /// window, which this daemon-mode process does not have) and a forced
    /// opaque backing: the app background is transparent and compositor
    /// blur never reaches a non-main window, so the letterbox regions
    /// would show the desktop through the ARGB surface otherwise
    /// (`service_window_backing`).
    ///
    /// An overlay cannot be moved, so its header bar does not drag; it
    /// gets grab bands along its edges instead (`overlay_edges`).
    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if self.measuring == Some(id) {
            return widget::Space::new()
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }
        // An overlay reports no focus to the app; it has the keyboard
        // whenever the user is working in it.
        let focused = self.overlay || self.core.focused_window().is_some_and(|f| f == id);
        let header = widget::header_bar()
            .title(window_title(self.path.as_deref()))
            .on_close(Message::Close)
            .focused(focused);
        // The floating preview shows the file and nothing else.
        let header = if self.overlay {
            header
        } else {
            header
                .on_drag(Message::WindowDrag(id))
                .end(about::menu_button(
                    self.menu_open,
                    false,
                    self.quick_switch.as_ref(),
                ))
        };
        // This window has no template to hang the drawer on.
        let content = match self.context_drawer() {
            Some(drawer) if !self.overlay => cosmic::widget::context_drawer(
                drawer.title,
                drawer.actions,
                drawer.header,
                drawer.footer,
                drawer.on_close,
                self.view(),
                drawer.content,
                about::drawer_width(self.window_size.width),
            )
            .into(),
            _ => self.view(),
        };
        let window = widget::container(
            widget::column::with_capacity(2)
                .push(header)
                .push(widget::container(content).height(Length::Fill))
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .class(service_window_backing());
        if !self.overlay {
            return window.into();
        }
        if let Some(drag) = &self.edge_drag {
            let framed = widget::container(window)
                .width(Length::Fixed(drag.size.width))
                .height(Length::Fixed(drag.size.height));
            let spread = widget::container(framed)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center);
            return widget::mouse_area(spread)
                .interaction(edge_cursor(drag.drag.edge()))
                .into();
        }
        overlay_edges(window.into(), self.window_size)
    }
}

impl App {
    fn set_drawer(&mut self, drawer: Option<Drawer>) {
        self.drawer = drawer;
        self.core.set_show_context(drawer.is_some());
    }

    /// One message's effect on the app, before the window is fitted to it.
    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::None => Task::none(),
            Message::Close => {
                release_viewer(&mut self.active);
                if !self.dbus_service {
                    // Closing the toolkit's event loop instead frees the
                    // Wayland connection while the toolkit's own Wayland
                    // thread may still be using it, which crashes.
                    end_process();
                }
                match self.dbus_window.or(self.core.main_window_id()) {
                    Some(id) => self.close_window(id),
                    None => Task::none(),
                }
            }
            Message::ToggleDrawer(drawer) => {
                self.menu_open = false;
                // The floating preview has no drawer.
                if !self.overlay {
                    self.set_drawer((self.drawer != Some(drawer)).then_some(drawer));
                }
                Task::none()
            }
            Message::ToggleMenu => {
                self.menu_open = !self.menu_open;
                if self.menu_open
                    && let Some(switch) = &mut self.quick_switch
                {
                    switch.refresh();
                }
                Task::none()
            }
            Message::CloseMenu => {
                self.menu_open = false;
                Task::none()
            }
            Message::OpenUrl(url) => cosmic::task::future(async move {
                // Waited for off the UI thread, so it leaves no zombie behind.
                let opened = tokio::task::spawn_blocking(move || {
                    std::process::Command::new("xdg-open").arg(&url).status()
                })
                .await;
                if !matches!(opened, Ok(Ok(status)) if status.success()) {
                    say!("{}: could not open the link", crate::BIN_NAME);
                }
                Message::None
            }),
            Message::OpenDialog => {
                self.menu_open = false;
                // The service shows what its caller asks for.
                if self.dbus_service {
                    Task::none()
                } else {
                    start::choose_file()
                }
            }
            Message::OpenPaths(paths) => match paths.first() {
                Some(path) if !self.dbus_service => {
                    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                    self.activate_path(&path)
                }
                _ => Task::none(),
            },
            Message::QuickSwitch(on) => {
                if let Some(switch) = &mut self.quick_switch {
                    switch.set(on);
                }
                Task::none()
            }
            Message::QuickKey(key) => {
                if let Some(switch) = &mut self.quick_switch {
                    switch.use_key(&key);
                }
                Task::none()
            }
            Message::Focused => {
                if let Some(switch) = &mut self.quick_switch {
                    switch.refresh();
                }
                Task::none()
            }
            Message::Escape => {
                if self.menu_open {
                    self.menu_open = false;
                    Task::none()
                } else if self.drawer.is_some() {
                    self.set_drawer(None);
                    Task::none()
                } else if self.full_screen.is_some() {
                    self.handle(Message::FullScreen)
                } else {
                    self.handle(Message::Close)
                }
            }
            Message::FullScreen => self.toggle_full_screen(),
            Message::WindowSizeKey(key) => self.size_key(key),
            Message::EdgeHover(point) => {
                self.edge_hover = Some(point);
                Task::none()
            }
            Message::EdgePressed(edge) => self.edge_pressed(edge),
            Message::EdgeMoved(point) => {
                if let Some(drag) = &mut self.edge_drag {
                    drag.size = drag.drag.moved(
                        (point.x, point.y),
                        drag.surface,
                        window_fit::MIN_WINDOW,
                        drag.room,
                    );
                    let size = drag.size;
                    self.set_viewport(size);
                }
                Task::none()
            }
            Message::EdgeReleased => self.edge_released(),
            #[cfg(feature = "media")]
            Message::MediaTick => {
                if let Some(path) = self.path.clone() {
                    poll_media(&mut self.active, &path);
                }
                Task::none()
            }
            #[cfg(feature = "media")]
            Message::MediaToggle => {
                if let ActiveViewer::Media(player) = &mut self.active {
                    player.toggle();
                }
                Task::none()
            }
            #[cfg(feature = "media")]
            Message::MediaSeek(secs) => {
                if let ActiveViewer::Media(player) = &mut self.active {
                    player.seek_by(secs);
                }
                Task::none()
            }
            Message::WindowDrag(id) => window::drag(id),
            Message::Navigate(offset) => {
                // In service mode the caller may step for itself.
                if self.dbus_service {
                    return self.update(Message::DbusCmd(Cmd::Navigate(offset)));
                }
                self.step_folder(offset)
            }
            Message::AnimTick => {
                if let ActiveViewer::Anim { timeline, idx } = &mut self.active {
                    let (next, _) = timeline.advance(*idx);
                    *idx = next;
                }
                Task::none()
            }
            Message::ImageDecoded(path, load, result) => {
                if !awaits(&self.active, self.path.as_deref(), &path, &load) {
                    return Task::none();
                }
                self.active = image_viewer(&path, result);
                self.svg_render_task()
            }
            Message::SvgZoom(f) => {
                if let ActiveViewer::Svg(state) = &mut self.active {
                    state.set_zoom(f);
                }
                self.svg_render_task()
            }
            Message::SvgFit => {
                if let ActiveViewer::Svg(state) = &mut self.active {
                    state.zoom = 1.0;
                }
                self.svg_render_task()
            }
            Message::WindowResized(id, size) => {
                if self.measuring == Some(id) || self.edge_drag.is_some() {
                    return Task::none();
                }
                if self.restoring.is_some() {
                    self.set_viewport(size);
                    self.restored(size);
                    return Task::none();
                }
                // This can arrive before `on_window_resize`, so the render
                // must not wait for that to update the viewport.
                self.set_viewport(size);
                let render = Task::batch([self.svg_render_task(), self.held_task(id, size)]);
                // Wayland names the window's output only once it is shown.
                let monitor = if self.screen.confirmed() {
                    Task::none()
                } else {
                    self.monitor_task()
                };
                Task::batch([render, monitor])
            }
            Message::WindowHeld(size, held) => {
                let user = self.user_resize.take_if(|(s, _)| *s == size);
                let dragged = user.is_some_and(|(_, dragged)| dragged);
                if self.scale_source.sets_scale(held, dragged)
                    && let Some(fitted) = self.fitted
                {
                    self.user_scale = window_fit::user_scale(size, fitted);
                    crate::trace("window", &format!("scale {:.3}", self.user_scale));
                }
                Task::none()
            }
            Message::MonitorSize(size) => {
                self.awaiting_monitor = false;
                if self.screen.monitor_reported(size) {
                    if let Some(m) = self.screen.monitor {
                        crate::trace("window", &format!("monitor {}x{}", m.width, m.height));
                    }
                    self.fit.size_again();
                }
                self.remember_display();
                if self.screen.confirmed() || self.monitor_asks_left == 0 {
                    return Task::none();
                }
                // The backend cannot name the monitor yet: ask again shortly.
                self.monitor_asks_left -= 1;
                cosmic::task::future(async {
                    tokio::time::sleep(MONITOR_ASK_INTERVAL).await;
                    Message::AskMonitor
                })
            }
            Message::AskMonitor => {
                if self.screen.confirmed() {
                    Task::none()
                } else {
                    self.monitor_task()
                }
            }
            Message::SvgRendered(path, wanted, result) => {
                if self.path.as_deref() != Some(path.as_path()) {
                    return Task::none();
                }
                let ActiveViewer::Svg(state) = &mut self.active else {
                    return Task::none();
                };
                if state.pending != Some(wanted) {
                    return Task::none();
                }
                state.pending = None;
                match result {
                    Ok((w, h, rgba)) => {
                        state.frame = Some(cosmic::widget::image::Handle::from_rgba(w, h, rgba));
                        state.frame_px = (w, h);
                        state.rendered_for = Some(wanted);
                    }
                    Err(reason) => {
                        self.active = ActiveViewer::Info(info::load_failed(&path, reason));
                        return Task::none();
                    }
                }
                // The window or zoom may have moved on while this rendered.
                let next = self.svg_render_task();
                let ActiveViewer::Svg(state) = &self.active else {
                    return next;
                };
                if state.is_fit() {
                    return next;
                }
                let logical = self.svg_logical_size();
                let recentre = if image::zoom_layout(logical, 1.0, self.viewport)
                    == image::ZoomLayout::Scrollable
                {
                    cosmic::iced::widget::scrollable::snap_to(
                        image_scroll_id(),
                        cosmic::iced::widget::scrollable::RelativeOffset {
                            x: Some(0.5),
                            y: Some(0.5),
                        },
                    )
                } else {
                    Task::none()
                };
                Task::batch([next, recentre])
            }
            Message::ImageZoom(f) => {
                if let ActiveViewer::Image(state) = &mut self.active {
                    let current = match state.zoom {
                        image::Zoom::Fit => 1.0,
                        image::Zoom::Factor(x) => x,
                    };
                    state.zoom = image::Zoom::Factor(image::clamp_factor(current * f));
                    // Keep the view centered across zoom steps: without a
                    // stable Id + snap, the scrollable resets to its origin
                    // and the image visually jumps toward the top-left.
                    if image::zoom_layout(state.dims, current * f, self.viewport)
                        == image::ZoomLayout::Scrollable
                    {
                        return cosmic::iced::widget::scrollable::snap_to(
                            image_scroll_id(),
                            cosmic::iced::widget::scrollable::RelativeOffset {
                                x: Some(0.5),
                                y: Some(0.5),
                            },
                        );
                    }
                }
                Task::none()
            }
            Message::ImageFit => {
                if let ActiveViewer::Image(state) = &mut self.active {
                    state.zoom = image::Zoom::Fit;
                }
                Task::none()
            }
            Message::MeshDrag(rect) => {
                match (&mut self.active, rect) {
                    (ActiveViewer::Mesh(state), Some(rect)) => {
                        if let Some((dx, dy)) = self.drag.delta(&rect) {
                            state.camera.rotate(dx, dy);
                        }
                        state.set_dragging(true);
                    }
                    (ActiveViewer::Mesh(state), None) => {
                        state.set_dragging(false);
                        self.drag.reset();
                    }
                    // Straggler drag events after a viewer switch.
                    _ => self.drag.reset(),
                }
                Task::none()
            }
            Message::MeshZoom(f) => {
                if let ActiveViewer::Mesh(state) = &mut self.active {
                    // f is a zoom factor (> 1 zooms in); dolly takes a
                    // distance factor, so invert: larger distance = smaller.
                    state.camera.dolly(1.0 / f);
                }
                Task::none()
            }
            Message::MeshReset => {
                if let ActiveViewer::Mesh(state) = &mut self.active {
                    state.reset_view();
                }
                Task::none()
            }
            Message::MeshWireframe => {
                if let ActiveViewer::Mesh(state) = &mut self.active {
                    state.wireframe = !state.wireframe;
                }
                Task::none()
            }
            Message::WindowOpened(id, size) if self.measuring == Some(id) => {
                // The measuring surface's size is the overlay's room.
                self.measuring = None;
                crate::trace(
                    "window",
                    &format!("free area {}x{}", size.width, size.height),
                );
                let reported = self.handle(Message::MonitorSize(Some(size)));
                Task::batch([overlay::close(id), reported])
            }
            Message::QuietEnded => {
                self.quiet_wake = None;
                Task::none()
            }
            Message::MeasuringClosed(id) => {
                if self.measuring != Some(id) {
                    return Task::none();
                }
                // No free area to read: fit to the monitor last seen, and
                // measure again shortly.
                self.measuring = None;
                crate::trace("window", "measuring surface closed");
                self.handle(Message::MonitorSize(None))
            }
            Message::WindowOpened(id, _) => {
                crate::trace("window", "opened");
                self.window_ready = true;
                self.fresh_window = true;
                self.fit
                    .window_opened(self.created, std::time::Instant::now());
                self.window_size = self.created;
                self.fit.file_shown();
                self.screen.window_opened();
                self.monitor_asks_left = MONITOR_ASKS;
                self.awaiting_monitor = true;
                let scale =
                    window::scale_factor(id).map(|s| cosmic::Action::from(Message::WindowScale(s)));
                Task::batch([scale, self.monitor_task()])
            }
            Message::WindowScale(scale) => {
                if self.screen.scale_reported(scale) {
                    crate::trace("window", &format!("scale {scale}"));
                    // Pictures are sized in physical pixels.
                    self.fit.size_again();
                    self.remember_display();
                    // The monitor's logical size moves with the scale.
                    return self.monitor_task();
                }
                Task::none()
            }
            Message::OfficePage(path, token, declared) => {
                if let Some(state) =
                    awaiting_office(&mut self.active, self.path.as_deref(), &path, &token)
                {
                    state.page_read(declared);
                }
                Task::none()
            }
            Message::OfficeLoaded(path, token, result) => {
                if let Some(state) =
                    awaiting_office(&mut self.active, self.path.as_deref(), &path, &token)
                {
                    state.loaded(result);
                    settle_office(&mut self.active);
                }
                Task::none()
            }
            #[cfg(feature = "pdf")]
            Message::OfficeConverted(path, token, result) => {
                if let Some(state) =
                    awaiting_office(&mut self.active, self.path.as_deref(), &path, &token)
                {
                    match result {
                        Ok((pdf, pages, w, h, rgba)) => {
                            // A page shape guessed before conversion gives
                            // way to the real one.
                            let guessed = state.page.unwrap_or(0.0);
                            if h > 0 && ((w as f32 / h as f32) / guessed - 1.0).abs() > 0.01 {
                                self.fit.size_again();
                            }
                            // The whole page with its margins, as a PDF
                            // opens; `f` switches to the width fit.
                            self.active = pdf_viewer(pdf, Ok((pages, w, h, rgba)));
                        }
                        Err(reason) => {
                            state.conversion_failed(reason);
                            settle_office(&mut self.active);
                        }
                    }
                }
                Task::none()
            }
            Message::OfficeSheet(index) => {
                if let ActiveViewer::Office(state) = &mut self.active {
                    state.show_sheet(index);
                }
                Task::none()
            }
            Message::ArchiveListed(path, load, result) => {
                if awaits(&self.active, self.path.as_deref(), &path, &load) {
                    self.active = match result {
                        Ok(listing) => ActiveViewer::Archive(listing),
                        Err(reason) => ActiveViewer::Info(info::load_failed(&path, reason)),
                    };
                }
                Task::none()
            }
            Message::MeshParsed(path, load, result) => {
                apply_mesh_parsed(&mut self.active, self.path.as_deref(), &path, &load, result);
                Task::none()
            }
            #[cfg(feature = "pdf")]
            Message::PdfParsed(path, load, result) => {
                if !awaits(&self.active, self.path.as_deref(), &path, &load) {
                    return Task::none();
                }
                self.active = pdf_viewer(path, result);
                Task::none()
            }
            #[cfg(feature = "pdf")]
            Message::PdfTurn(delta) => {
                if let ActiveViewer::Pdf {
                    pages,
                    page,
                    loading,
                    ..
                } = &mut self.active
                {
                    let max = (*pages as i32 - 1).max(0);
                    let next = (*page as i32 + delta).clamp(0, max) as u32;
                    if next != *page {
                        *page = next;
                        *loading = true;
                    }
                }
                Task::none()
            }
            #[cfg(feature = "pdf")]
            Message::PdfZoom(f) => {
                if let ActiveViewer::Pdf { scale, loading, .. } = &mut self.active {
                    let next = (*scale * f).clamp(pdf::MIN_SCALE, pdf::MAX_SCALE);
                    if (next - *scale).abs() > f32::EPSILON {
                        *scale = next;
                        *loading = true;
                    }
                }
                Task::none()
            }
            #[cfg(feature = "pdf")]
            Message::PdfRendered(path, made_for, result) => {
                let k = self.px_per_unit();
                let ActiveViewer::Pdf {
                    path: active_path,
                    page,
                    scale,
                    fit,
                    dims,
                    loaded,
                    loading,
                    requested,
                    pending,
                    ..
                } = &mut self.active
                else {
                    return Task::none();
                };
                if *active_path != path || !*pending || *requested != made_for {
                    return Task::none();
                }
                *pending = false;
                if (*page, *scale, *fit) != (made_for.page, made_for.scale, made_for.fit) {
                    // Turned or zoomed since; `pdf_refresh` asks for that now.
                    return Task::none();
                }
                // A resize leaves the reader where they are.
                let user_change = std::mem::take(loading);
                let rendered = match result {
                    Ok(rendered) => rendered,
                    Err(reason) => {
                        // The page on screen outlives a file that is gone.
                        if user_change {
                            self.active = ActiveViewer::Info(info::load_failed(&path, reason));
                        }
                        return Task::none();
                    }
                };
                *dims = image::Dimensions {
                    width: rendered.width,
                    height: rendered.height,
                };
                *loaded = Some(cosmic::widget::image::Handle::from_rgba(
                    rendered.width,
                    rendered.height,
                    rendered.rgba,
                ));
                // Zoomed past the largest render: stay at what it shows, so
                // the next step out is visible.
                if *scale > 1.0 && rendered.zoom < *scale {
                    *scale = rendered.zoom.max(1.0);
                    requested.scale = *scale;
                }
                if !user_change {
                    return Task::none();
                }
                let zoomed = (*scale - 1.0).abs() > f32::EPSILON;
                if !zoomed && *fit == pdf::Fit::Width {
                    return scroll_pdf_to_top();
                }
                // A fresh scrollable anchors at the top-left (or keeps a
                // stale offset from the previous render); recentre so zoom
                // steps keep the page centered, like the image viewer.
                if zoomed
                    && image::zoom_layout(logical(*dims, k), 1.0, self.viewport)
                        == image::ZoomLayout::Scrollable
                {
                    return cosmic::iced::widget::scrollable::snap_to(
                        pdf_scroll_id(),
                        cosmic::iced::widget::scrollable::RelativeOffset {
                            x: Some(0.5),
                            y: Some(0.5),
                        },
                    );
                }
                Task::none()
            }
            Message::ViewerKey(c) => match c {
                '+' | '-' => {
                    let f = if c == '+' { 1.25 } else { 0.8 };
                    match &mut self.active {
                        ActiveViewer::Image(_) => {
                            return self.update(Message::ImageZoom(f));
                        }
                        ActiveViewer::Svg(_) => {
                            return self.update(Message::SvgZoom(f));
                        }
                        ActiveViewer::Mesh(state) => state.camera.dolly(1.0 / f),
                        #[cfg(feature = "pdf")]
                        ActiveViewer::Pdf { .. } => {
                            return self.update(Message::PdfZoom(f));
                        }
                        _ => {}
                    }
                    Task::none()
                }
                'f' => {
                    if matches!(self.active, ActiveViewer::Image(_)) {
                        return self.update(Message::ImageFit);
                    }
                    if matches!(self.active, ActiveViewer::Svg(_)) {
                        return self.update(Message::SvgFit);
                    }
                    #[cfg(feature = "pdf")]
                    if let ActiveViewer::Pdf {
                        scale,
                        fit,
                        loading,
                        ..
                    } = &mut self.active
                    {
                        *loading = true;
                        // Zoomed: back to the current fit. Fitted: the other fit.
                        if (*scale - 1.0).abs() > f32::EPSILON {
                            *scale = 1.0;
                            return Task::none();
                        }
                        // The width fit shows the page with its side margins
                        // trimmed.
                        *fit = fit.toggled();
                        return scroll_pdf_to_top();
                    }
                    Task::none()
                }
                'r' => {
                    if matches!(self.active, ActiveViewer::Mesh(_)) {
                        return self.update(Message::MeshReset);
                    }
                    #[cfg(feature = "pdf")]
                    if let ActiveViewer::Pdf { scale, loading, .. } = &mut self.active {
                        // Reset zoom to 1.0, mirroring MeshReset.
                        if (*scale - 1.0).abs() > f32::EPSILON {
                            *scale = 1.0;
                            *loading = true;
                        }
                    }
                    Task::none()
                }
                // Page turn for the PDF viewer: Up/Down move between sibling
                // files and Left/Right seek media, so `,` / `.` turn pages.
                ',' | '.' => {
                    let delta = if c == '.' { 1 } else { -1 };
                    #[cfg(feature = "pdf")]
                    if matches!(self.active, ActiveViewer::Pdf { .. }) {
                        return self.update(Message::PdfTurn(delta));
                    }
                    if let ActiveViewer::Office(state) = &mut self.active {
                        state.step_sheet(delta);
                    }
                    Task::none()
                }
                'm' => {
                    if let ActiveViewer::Text(state) = &mut self.active {
                        state.toggle_source();
                    }
                    Task::none()
                }
                'w' => {
                    if matches!(self.active, ActiveViewer::Mesh(_)) {
                        return self.update(Message::MeshWireframe);
                    }
                    Task::none()
                }
                _ => Task::none(),
            },
            Message::DbusCmd(cmd) => {
                let mut close_measuring = Task::none();
                if matches!(cmd, Cmd::WindowClosed) {
                    self.dbus_window = None;
                    self.window_ready = false;
                    release_viewer(&mut self.active);
                    if let Some(id) = self.measuring.take() {
                        close_measuring = overlay::close(id);
                    }
                    self.overlay = false;
                    self.user_scale = 1.0;
                    self.edge_hover = None;
                    self.edge_drag = None;
                    self.full_screen = None;
                    self.restoring = None;
                    self.full_screen_size = None;
                    self.user_resize = None;
                    self.scale_source = window_fit::ScaleSource::default();
                    self.menu_open = false;
                    self.set_drawer(None);
                }
                if let Cmd::ShowFile { parent_handle, .. } = &cmd {
                    // parent_handle is reserved for window parenting (v1:
                    // informational only).
                    say!("cosmic-ext-previewer: ShowFile parent={parent_handle}");
                }
                let stepped = match dbus::step(&mut self.dbus_session, cmd) {
                    Out::OpenOrReplace(uri) => self.dbus_open(&uri),
                    Out::CloseWindow => {
                        release_viewer(&mut self.active);
                        match self.dbus_window {
                            Some(id) => self.close_window(id),
                            None => Task::none(),
                        }
                    }
                    Out::EmitClosed => {
                        let Some(emitter) = self.dbus_emitter.clone() else {
                            return Task::none();
                        };
                        // Exit only after the signal is on the bus.
                        let exit = self.dbus_service && self.dbus_window.is_none();
                        cosmic::task::future(async move {
                            let _ = dbus::PreviewerInterface::closed(&emitter).await;
                            if exit {
                                Message::DbusExit
                            } else {
                                Message::None
                            }
                        })
                    }
                    Out::EmitNext => {
                        let Some(emitter) = self.dbus_emitter.clone() else {
                            return Task::none();
                        };
                        cosmic::task::future(async move {
                            let _ = dbus::PreviewerInterface::next_requested(&emitter).await;
                            Message::None
                        })
                    }
                    Out::EmitPrev => {
                        let Some(emitter) = self.dbus_emitter.clone() else {
                            return Task::none();
                        };
                        cosmic::task::future(async move {
                            let _ = dbus::PreviewerInterface::prev_requested(&emitter).await;
                            Message::None
                        })
                    }
                    Out::Step(offset) => {
                        let task = self.step_folder(offset);
                        if let Some(path) = &self.path {
                            self.dbus_session.stepped(path);
                        }
                        task
                    }
                    Out::Noop => Task::none(),
                };
                Task::batch([close_measuring, stepped])
            }
            Message::DbusConnected(emitter) => {
                self.dbus_emitter = Some(emitter);
                Task::none()
            }
            Message::DbusExit => {
                // Stale-exit guard: a ShowFile racing in ahead of the Closed
                // emit re-opened a window; don't kill the new session.
                if self.dbus_window.is_none() {
                    end_process();
                }
                Task::none()
            }
        }
    }
}

impl App {
    /// The window to address for title/pane operations: the service window
    /// when it exists, else the main (standalone) window.
    fn window_id(&self) -> Option<window::Id> {
        self.dbus_window.or(self.core.main_window_id())
    }

    /// The pixels a page has in this window, under the header bar and above
    /// the page number.
    #[cfg(feature = "pdf")]
    fn pdf_area(&self) -> (u32, u32) {
        // A main window's template pads its content; the service window has
        // none.
        let (sides, bottom) = if self.dbus_service {
            (0.0, 0.0)
        } else {
            (
                2.0 * window_fit::TEMPLATE_PADDING,
                window_fit::TEMPLATE_PADDING,
            )
        };
        let footer = window_fit::measure::BODY_LINE_HEIGHT;
        let k = self.px_per_unit();
        let px = |v: f32| (v * k).round().max(1.0) as u32;
        (
            px(self.viewport.0 - sides),
            px(self.viewport.1 - header_height() - footer - bottom),
        )
    }

    /// Starts a render when the page on screen was not made for what the
    /// window now shows. One render runs at a time; when it lands the state
    /// is checked again.
    #[cfg(feature = "pdf")]
    fn pdf_refresh(&mut self) -> Task<Message> {
        let area = self.pdf_area();
        let ActiveViewer::Pdf {
            path,
            page,
            scale,
            fit,
            requested,
            pending,
            ..
        } = &mut self.active
        else {
            return Task::none();
        };
        let wanted = PdfRender {
            page: *page,
            scale: *scale,
            fit: *fit,
            area,
        };
        let same_view = (wanted.page, wanted.scale, wanted.fit)
            == (requested.page, requested.scale, requested.fit);
        if *pending || (same_view && !area_differs(requested.area, area)) {
            return Task::none();
        }
        *requested = wanted;
        *pending = true;
        pdf_render_async(path.clone(), wanted)
    }

    /// Shows the file `offset` places along in the current one's folder, if
    /// there is one.
    fn step_folder(&mut self, offset: isize) -> Task<Message> {
        let Some(current) = self.path.clone() else {
            return Task::none();
        };
        let Some(next) = keys::neighbor(&current, &keys::siblings(&current), offset) else {
            return Task::none();
        };
        self.activate_path(&next)
    }

    /// Point `self.path`/`self.active` at a new file (shared by standalone
    /// Navigate and dbus OpenOrReplace) and dispatch viewer loads.
    fn activate_path(&mut self, path: &Path) -> Task<Message> {
        self.show_file(path);
        self.shown_file_tasks(path)
    }

    /// Points `self.path`/`self.active` at a new file.
    fn show_file(&mut self, path: &Path) {
        self.path = Some(path.to_path_buf());
        switch_viewer(&mut self.active, path, &self.registry);
        self.fit.file_shown();
        // Any in-flight mesh drag died with the old viewer; drop its
        // tracker state so a later gesture doesn't compare against it.
        self.drag.reset();
    }

    /// The new file's loads, and its title in the window.
    fn shown_file_tasks(&mut self, path: &Path) -> Task<Message> {
        let Some(id) = self.window_id() else {
            return self.viewer_load_task();
        };
        let title = file_name_or(path, about::NAME);
        self.set_header_title(title.clone());
        let title_task = Task::batch([
            self.set_window_title(title, id),
            cosmic::iced::widget::scrollable::snap_to(
                content_scroll_id(),
                cosmic::iced::widget::scrollable::RelativeOffset {
                    x: Some(0.0),
                    y: Some(0.0),
                },
            ),
        ]);
        // The overlay keeps the room measured as it opened, on its own
        // output; measuring again would read whichever output is active.
        let monitor = if self.overlay {
            Task::none()
        } else {
            self.monitor_task()
        };
        Task::batch([self.viewer_load_task(), title_task, monitor])
    }

    /// Records the window's size, in iced logical units, as the viewport.
    fn set_viewport(&mut self, size: cosmic::iced::Size) {
        let scale = self.core.scale_factor();
        if scale > 0.0 {
            self.viewport = (size.width / scale, size.height / scale);
        }
    }

    /// Writes the monitor and scale to disk when they differ from what is
    /// remembered there, so the next window opens at its file's size.
    fn remember_display(&mut self) {
        // The overlay's room is its free area, not the monitor.
        let Some(now) = self
            .screen
            .to_remember()
            .filter(|_| crate::wayland_session() && !self.overlay)
        else {
            return;
        };
        if self.seen != Some(now) {
            window_fit::memory::store(now);
            self.seen = Some(now);
        }
    }

    /// Asks for the monitor's size; the answer arrives as `MonitorSize`.
    fn monitor_task(&mut self) -> Task<Message> {
        if self.overlay {
            // The overlay's room is measured by a surface of its own.
            if !self.window_ready || self.measuring.is_some() {
                return Task::none();
            }
            let id = window::Id::unique();
            self.measuring = Some(id);
            return overlay::measure(id);
        }
        match self.window_id() {
            Some(id) if self.window_ready => window::monitor_size(id)
                .map(|size| cosmic::Action::from(Message::MonitorSize(size))),
            _ => Task::none(),
        }
    }

    /// Asks whether the xdg window, just reported at `size`, is maximized
    /// or full screen; the overlay is neither.
    fn held_task(&self, id: window::Id, size: cosmic::iced::Size) -> Task<Message> {
        if self.overlay || self.window_id() != Some(id) {
            return Task::none();
        }
        window::is_maximized(id).then(move |maximized| {
            window::mode(id).map(move |mode| {
                cosmic::Action::from(Message::WindowHeld(
                    size,
                    maximized || mode == window::Mode::Fullscreen,
                ))
            })
        })
    }

    /// A wake-up for when a user resize's quiet time ends, so a file shown
    /// during it is still fitted if nothing else happens; one at a time.
    fn wake_after_quiet(&mut self, now: std::time::Instant) -> Task<Message> {
        let Some(left) = self.fit.quiet_left(now) else {
            return Task::none();
        };
        let at = now + left;
        if self.quiet_wake.is_some_and(|wake| wake >= at) {
            return Task::none();
        }
        self.quiet_wake = Some(at);
        cosmic::task::future(async move {
            tokio::time::sleep(left).await;
            Message::QuietEnded
        })
    }

    /// Resizes the window to suit the file on show, when the file may
    /// still size it (see `window_fit::Tracker`). A file still loading
    /// gives a fresh window its kind's stand-in size and otherwise leaves
    /// the window alone until its own size is known.
    fn fit_task(&mut self) -> Task<Message> {
        let now = std::time::Instant::now();
        let Some(id) = self.window_id() else {
            return Task::none();
        };
        if !self.window_ready
            || self.awaiting_monitor
            || self.edge_drag.is_some()
            || self.full_screen.is_some()
            || self.restoring.is_some()
        {
            return Task::none();
        }
        if !self.fit.wants_fit(now) {
            return self.wake_after_quiet(now);
        }
        let Some((content, chrome, known)) = content_size(&self.active) else {
            return Task::none();
        };
        if !known && !self.fresh_window {
            return Task::none();
        }
        self.fresh_window = false;
        let display = window_fit::Display {
            monitor: self.screen.monitor,
            scale: self.px_per_unit(),
        };
        let fitted = window_fit::fitted_window(content, display, chrome);
        self.fitted = Some(fitted);
        let size = window_fit::scaled(fitted, self.user_scale, self.room());
        let send = self.fit.ask(size, known, now);
        crate::trace(
            "window",
            &format!(
                "fit {content:?} -> {}x{} at scale {:.3}: {}x{} ({}{})",
                fitted.width,
                fitted.height,
                self.user_scale,
                size.width,
                size.height,
                if known { "final" } else { "stand-in" },
                if send { "" } else { ", already that size" }
            ),
        );
        if !send {
            return Task::none();
        }
        self.resize_window(id, size)
    }

    /// Resizes the service or standalone window (the overlay, if it is one).
    fn resize_window(&self, id: window::Id, size: cosmic::iced::Size) -> Task<Message> {
        // Both take the backend's logical units, which do not include the
        // app's own scale.
        let app_scale = self.core.scale_factor();
        if self.overlay {
            overlay::resize(id, size, app_scale)
        } else {
            window::resize(
                id,
                cosmic::iced::Size::new(size.width * app_scale, size.height * app_scale),
            )
        }
    }

    fn close_window(&self, id: window::Id) -> Task<Message> {
        if self.overlay {
            overlay::close(id)
        } else {
            window::close(id)
        }
    }

    /// The most room a window may take: the overlay's free area, else the
    /// monitor.
    fn room(&self) -> cosmic::iced::Size {
        self.screen
            .monitor
            .and_then(window_fit::sane_monitor)
            .unwrap_or(window_fit::FALLBACK_MONITOR)
    }

    /// Ctrl+= and Ctrl+- resize the window by a step about its center, and
    /// the user's scale goes with it to later files; Ctrl+0 drops the scale
    /// and fits the file on show again.
    fn size_key(&mut self, key: SizeKey) -> Task<Message> {
        let Some(id) = self.window_id() else {
            return Task::none();
        };
        if !self.window_ready
            || self.edge_drag.is_some()
            || self.full_screen.is_some()
            || self.restoring.is_some()
        {
            return Task::none();
        }
        let grow = match key {
            SizeKey::Reset => {
                self.user_scale = 1.0;
                self.fit.refit();
                crate::trace("window", "scale reset");
                return Task::none();
            }
            SizeKey::Grow => true,
            SizeKey::Shrink => false,
        };
        let size = window_fit::stepped(self.window_size, grow, self.room());
        if let Some(fitted) = self.fitted {
            self.user_scale = window_fit::user_scale(size, fitted);
        }
        let now = std::time::Instant::now();
        self.fit.ask(size, true, now);
        self.fit.user_sized(now);
        crate::trace(
            "window",
            &format!(
                "{} to {}x{}, scale {:.3}",
                if grow { "grow" } else { "shrink" },
                size.width,
                size.height,
                self.user_scale
            ),
        );
        self.resize_window(id, size)
    }

    /// A press on an overlay edge: the overlay spreads over its free area
    /// and draws the window inside it while the drag lasts.
    fn edge_pressed(&mut self, edge: window_fit::Edge) -> Task<Message> {
        let Some(id) = self.window_id() else {
            return Task::none();
        };
        // The free area must be known: the overlay takes a size asked for
        // as its own at once.
        if !self.overlay
            || !self.screen.confirmed()
            || self.full_screen.is_some()
            || self.restoring.is_some()
        {
            return Task::none();
        }
        let size = self.window_size;
        let point = self
            .edge_hover
            .map_or((size.width / 2.0, size.height / 2.0), |p| (p.x, p.y));
        let room = self.room();
        self.edge_drag = Some(EdgeDrag {
            drag: window_fit::Drag::new(edge, size, point),
            size,
            surface: size,
            room,
        });
        crate::trace(
            "window",
            &format!("drag {edge:?} from {:.0},{:.0}", point.0, point.1),
        );
        overlay::spread(id, room, self.core.scale_factor())
    }

    /// The end of an overlay edge drag: the overlay takes the size the
    /// window was dragged to, and the user's scale goes with it to later
    /// files.
    fn edge_released(&mut self) -> Task<Message> {
        let Some(drag) = self.edge_drag.take() else {
            return Task::none();
        };
        let Some(id) = self.window_id() else {
            return Task::none();
        };
        let size = drag.size;
        if let Some(fitted) = self.fitted {
            self.user_scale = window_fit::user_scale(size, fitted);
        }
        let now = std::time::Instant::now();
        self.fit.ask(size, true, now);
        self.fit.user_sized(now);
        self.window_size = size;
        self.set_viewport(size);
        crate::trace(
            "window",
            &format!(
                "dragged to {}x{}, scale {:.3}",
                size.width, size.height, self.user_scale
            ),
        );
        // Asked for even when the tracker has the window at this size: the
        // spread overlay is not.
        overlay::resize(id, size, self.core.scale_factor())
    }

    /// A size reported while the overlay leaves full screen: the first that
    /// is not the full-screen size ends it.
    fn restored(&mut self, size: cosmic::iced::Size) {
        let near = |a: cosmic::iced::Size, b: cosmic::iced::Size| {
            (a.width - b.width).abs() <= 2.0 && (a.height - b.height).abs() <= 2.0
        };
        crate::trace(
            "window",
            &format!("leaving full screen: {}x{}", size.width, size.height),
        );
        if self.full_screen_size.is_some_and(|full| near(size, full)) {
            return;
        }
        self.restoring = None;
        self.full_screen_size = None;
        self.window_size = size;
    }

    /// F11: the overlay covers its whole output; again, and it is back at
    /// its size. An ordinary window has the compositor's own full screen
    /// and maximize instead: cosmic-comp brings a window out of full screen
    /// at a size of its own, which the window then keeps as the layout's.
    fn toggle_full_screen(&mut self) -> Task<Message> {
        let Some(id) = self.window_id() else {
            return Task::none();
        };
        if !self.overlay || !self.window_ready || self.edge_drag.is_some() {
            return Task::none();
        }
        let app_scale = self.core.scale_factor();
        match self.full_screen.take() {
            None => {
                self.full_screen = Some(self.window_size);
                crate::trace("window", "full screen on");
                overlay::full_screen(id, true, self.window_size, app_scale)
            }
            Some(back) => {
                self.restoring = Some(back);
                crate::trace("window", "full screen off");
                overlay::full_screen(id, false, back, app_scale)
            }
        }
    }

    /// Off-thread work the freshly chosen viewer needs before it can show
    /// its file.
    fn viewer_load_task(&self) -> Task<Message> {
        match &self.active {
            ActiveViewer::ImageLoading(p, guard, _) => decode_async(p.clone(), guard.token()),
            ActiveViewer::MeshLoading(p, guard) => parse_async(p.clone(), guard.token()),
            ActiveViewer::ArchiveLoading(p, guard) => list_archive_async(p.clone(), guard.token()),
            #[cfg(feature = "pdf")]
            ActiveViewer::PdfLoading(p, guard) => pdf_parse_async(p.clone(), guard.token()),
            ActiveViewer::Office(state) => office_tasks(state),
            _ => Task::none(),
        }
    }

    /// dbus `OpenOrReplace`: create the preview window on first open, then
    /// run the normal open flow.
    fn dbus_open(&mut self, uri: &str) -> Task<Message> {
        let Some(path) = dbus::uri_to_path(uri) else {
            say!("cosmic-ext-previewer: ignoring non-file uri {uri:?}");
            return Task::none();
        };
        // Headless-safe: window creation failures surface as events, not
        // panics; the service stays up either way.
        if self.dbus_window.is_none() {
            self.show_file(&path);
            self.created = opening_size(
                &self.active,
                self.screen.monitor.map(|monitor| window_fit::memory::Seen {
                    monitor,
                    scale: self.px_per_unit(),
                }),
            );
            self.window_size = self.created;
            self.overlay = overlay::available();
            let spawn = if self.overlay {
                let id = window::Id::unique();
                self.dbus_window = Some(id);
                overlay::open(id, self.created, self.core.scale_factor())
            } else {
                let (id, spawn) = window::open(dbus_window_settings(self.created));
                self.dbus_window = Some(id);
                spawn.map(|_| cosmic::Action::from(Message::None))
            };
            let open = self.shown_file_tasks(&path);
            return Task::batch([spawn, open]);
        }
        self.activate_path(&path)
    }

    fn view_text<'a>(&self, state: &'a text::State) -> Element<'a, Message> {
        let spacing = cosmic::theme::spacing();
        let body: Element<'_, Message> = match &state.markdown {
            Some(items) if !state.show_source => {
                widget::container(markdown::view(items, |_link| Message::None))
                    .padding(cosmic::iced::Padding::ZERO.right(spacing.space_s))
                    .into()
            }
            _ => text::source_view(state, cosmic::theme::is_dark()),
        };
        let mut column = widget::column::with_capacity(3).spacing(spacing.space_xxs);
        if let Some(note) = &state.note {
            column = column.push(widget::text(note.clone()));
        }
        if state.truncated {
            column = column.push(widget::text(format!(
                "Preview truncated: showing first {}",
                info::human_size(text::MAX_READ_BYTES as u64)
            )));
        }
        // Fill the window so the wheel works anywhere and the scrollbar
        // sits at the window edge, not beside the longest line.
        column = column.push(
            widget::scrollable(body)
                .id(content_scroll_id())
                .width(Length::Fill)
                .height(Length::Fill),
        );
        widget::container(column.width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(spacing.space_xxs)
            .into()
    }

    fn view_anim(&self, timeline: &anim::FrameTimeline, idx: usize) -> Element<'_, Message> {
        widget::container(
            widget::image(&timeline.frames[idx]).content_fit(cosmic::iced::ContentFit::Contain),
        )
        .center(Length::Fill)
        .into()
    }

    fn view_image_loading(&self) -> Element<'_, Message> {
        widget::container(widget::text("loading…"))
            .center(Length::Fill)
            .into()
    }

    #[cfg(feature = "pdf")]
    fn view_pdf(
        &self,
        pages: u32,
        page: u32,
        // The fit at scale 1.0; `None` while zoomed.
        fitted: Option<pdf::Fit>,
        dims: image::Dimensions,
        loaded: &Option<cosmic::widget::image::Handle>,
        loading: bool,
    ) -> Element<'_, Message> {
        let page_area: Element<'_, Message> = match loaded {
            // Width fit: the page spans the window, whatever size it was
            // rendered at, and scrolls down.
            Some(handle) if fitted == Some(pdf::Fit::Width) => {
                let handle = handle.clone();
                widget::responsive(move |size| {
                    let height = size.width * dims.height as f32 / dims.width.max(1) as f32;
                    widget::scrollable(
                        widget::image(handle.clone())
                            .width(Length::Fixed(size.width))
                            .height(Length::Fixed(height))
                            .content_fit(cosmic::iced::ContentFit::Contain),
                    )
                    .id(pdf_scroll_id())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
                })
                .into()
            }
            // Page fit: the page fills the window in one direction; the render
            // is made at that size.
            Some(handle) if fitted == Some(pdf::Fit::Page) => widget::container(
                widget::image(handle)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(cosmic::iced::ContentFit::Contain),
            )
            .center(Length::Fill)
            .into(),
            // Explicit zoom: the render is `dims` logical units of the
            // screen's pixels, so display it at that size via Fixed — Contain
            // would shrink an over-window render back to window-fit, making
            // zoom visually inert. Same layout decision as view_image.
            Some(handle) => {
                let img = widget::image(handle)
                    .width(Length::Fixed(dims.width as f32))
                    .height(Length::Fixed(dims.height as f32));
                // Undersized content anchors top-left inside a scrollable —
                // center it directly instead; only scroll when it overflows.
                match image::zoom_layout(dims, 1.0, self.viewport) {
                    image::ZoomLayout::Centered => {
                        widget::container(img).center(Length::Fill).into()
                    }
                    image::ZoomLayout::Scrollable => widget::scrollable(img)
                        .id(pdf_scroll_id())
                        // Default direction is vertical-only, which clamps
                        // the child's width to the viewport — the page could
                        // never grow past the window width. Both axes must
                        // scroll for zoom-and-clip behavior.
                        .direction(cosmic::iced::widget::scrollable::Direction::Both {
                            vertical: Default::default(),
                            horizontal: Default::default(),
                        })
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into(),
                }
            }
            None => widget::container(widget::text("loading…"))
                .center(Length::Fill)
                .into(),
        };
        let footer = if loading {
            widget::text("loading…")
        } else {
            widget::text(format!("page {} / {}", page + 1, pages))
        };
        widget::column::with_capacity(2)
            .push(widget::container(page_area).height(Length::Fill))
            .push(
                // Centered horizontally only: a Fill height here would take
                // half the window from the page above it.
                widget::container(footer).center_x(Length::Fill),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    #[cfg(feature = "media")]
    fn view_media(&self, player: &media::Player) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let stage: Element<'_, Message> = if let Some(frame) = &player.frame {
            widget::container(
                widget::image(frame.handle.clone())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(cosmic::iced::ContentFit::Contain),
            )
            .center(Length::Fill)
            .into()
        } else if player.duration.is_some() {
            self.view_audio_card(player)
        } else {
            self.view_image_loading()
        };
        let state = match player.state {
            media::PlayState::Playing => "Playing",
            media::PlayState::Paused => "Paused",
            media::PlayState::Ended => "Ended",
        };
        let transport = widget::row::with_capacity(3)
            .push(widget::text(state))
            .push(
                cosmic::iced::widget::progress_bar(
                    0.0..=1.0,
                    media::progress_fraction(player.position, player.duration),
                )
                .length(Length::Fill)
                .girth(6.0),
            )
            .push(widget::text(media::transport_label(
                player.position,
                player.duration,
            )))
            .spacing(spacing.space_s)
            .align_y(cosmic::iced::Alignment::Center);
        widget::column::with_capacity(2)
            .push(widget::container(stage).height(Length::Fill))
            .push(widget::container(transport).padding(spacing.space_s))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// Audio stage: embedded cover art when present, with the tags below it.
    #[cfg(feature = "media")]
    fn view_audio_card(&self, player: &media::Player) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let tags = &player.tags;
        let title = tags.title.clone().unwrap_or_else(|| {
            file_name_or(self.path.as_deref().unwrap_or(Path::new("")), "Audio")
        });
        let mut column = widget::column::with_capacity(4)
            .spacing(spacing.space_s)
            .align_x(cosmic::iced::Alignment::Center);
        if let Some(art) = player.cover.clone() {
            column = column.push(
                widget::container(
                    widget::image(art)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .content_fit(cosmic::iced::ContentFit::Contain),
                )
                .center(Length::Fill),
            );
        }
        column = column.push(widget::text::title3(title));
        if let Some(artist) = &tags.artist {
            column = column.push(widget::text::body(artist.clone()));
        }
        if let Some(album) = &tags.album {
            column = column.push(widget::text::caption(album.clone()));
        }
        let card = widget::container(column)
            .width(Length::Fill)
            .padding(spacing.space_m);
        if player.cover.is_some() {
            card.height(Length::Fill).into()
        } else {
            card.center(Length::Fill).into()
        }
    }

    fn view_mesh<'a>(&'a self, state: &'a mesh::State) -> Element<'a, Message> {
        let scale = self.screen.scale * self.core.scale_factor();
        // Sized to the space the view really gets, so a resting frame maps
        // one to one onto the screen's pixels. While dragging, render()
        // returns a reduced-resolution handle (LOD_SCALE × that size);
        // Fill + Contain upscales it back, trading sharpness for speed.
        let img = widget::responsive(move |size| {
            widget::image(mesh_frame(state, size, scale))
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(cosmic::iced::ContentFit::Contain)
                .into()
        });
        let view: Element<'_, Message> = crate::mouse_area::MouseArea::new(img)
            .on_drag(|rect| Message::MeshDrag(Some(rect)))
            .on_drag_end(|_| Message::MeshDrag(None))
            .on_scroll(|delta| match delta {
                // winit reports wheel-up as y > 0: zoom IN there, OUT on
                // y < 0 (wheel-down), matching keyboard +/- via dolly(1/f).
                cosmic::iced::mouse::ScrollDelta::Pixels { y, .. } => {
                    Some(Message::MeshZoom(if y < 0.0 { 0.9 } else { 1.1 }))
                }
                cosmic::iced::mouse::ScrollDelta::Lines { y, .. } => {
                    Some(Message::MeshZoom(if y < 0.0 { 0.9 } else { 1.1 }))
                }
            })
            .into();
        // A load cut short says so, beside the model, never silently.
        match &state.note {
            Some(note) => {
                let spacing = cosmic::theme::spacing();
                widget::column::with_capacity(2)
                    .spacing(spacing.space_xxs)
                    .push(widget::text(note.clone()))
                    .push(view)
                    .padding(spacing.space_xxs)
                    .into()
            }
            None => view,
        }
    }

    fn view_font(&self, data: &font::FontData) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let mut column = widget::column::with_capacity(1 + data.rows.len())
            .spacing(spacing.space_s)
            .push(widget::text::heading(data.family.clone()));
        let dark = cosmic::theme::active().cosmic().is_dark;
        for row in &data.rows {
            let handle = if dark { &row.dark_ink } else { &row.light_ink };
            column = column.push(
                widget::image(handle)
                    .width(Length::Fixed(row.logical_width))
                    .height(Length::Fixed(row.logical_height)),
            );
        }
        widget::container(widget::scrollable(column).id(content_scroll_id()))
            .center(Length::Fill)
            .padding(spacing.space_m)
            .into()
    }

    /// Physical pixels per logical unit of this window.
    fn px_per_unit(&self) -> f32 {
        self.screen.scale * self.core.scale_factor()
    }

    /// The size, in logical units, the current drawing frame occupies at
    /// its zoom.
    fn svg_logical_size(&self) -> image::Dimensions {
        let ActiveViewer::Svg(state) = &self.active else {
            return image::Dimensions {
                width: 0,
                height: 0,
            };
        };
        let k = self.px_per_unit();
        image::Dimensions {
            width: (state.frame_px.0 as f32 / k).round() as u32,
            height: (state.frame_px.1 as f32 / k).round() as u32,
        }
    }

    /// Starts a drawing render when the frame on screen no longer matches
    /// the window and zoom. One render runs at a time; when it lands the
    /// state is checked again.
    fn svg_render_task(&mut self) -> Task<Message> {
        let k = self.px_per_unit();
        let viewport = self.viewport;
        let (Some(path), ActiveViewer::Svg(state)) = (self.path.clone(), &mut self.active) else {
            return Task::none();
        };
        let wanted = state.wanted(viewport, k);
        if state.pending.is_some() || !state.is_stale(wanted) {
            return Task::none();
        }
        state.pending = Some(wanted);
        let doc = state.doc.clone();
        cosmic::task::future(async move {
            let size = svg::render_size(doc.size(), wanted);
            let result = svg::render_limited(&doc, size);
            Message::SvgRendered(path, wanted, result)
        })
    }

    fn view_svg(&self, state: &svg::State) -> Element<'_, Message> {
        let Some(frame) = &state.frame else {
            return self.view_image_loading();
        };
        let k = self.px_per_unit();
        let shown = image::State {
            handle: frame.clone(),
            dims: image::Dimensions {
                width: state.frame_px.0,
                height: state.frame_px.1,
            },
            zoom: if state.is_fit() {
                image::Zoom::Fit
            } else {
                image::Zoom::Factor(1.0 / k)
            },
        };
        self.view_image(&shown)
    }

    fn view_image(&self, state: &image::State) -> Element<'_, Message> {
        match state.zoom {
            image::Zoom::Fit => widget::container(
                widget::image(&state.handle).content_fit(cosmic::iced::ContentFit::Contain),
            )
            .center(Length::Fill)
            .into(),
            image::Zoom::Factor(f) => {
                let img = widget::image(&state.handle)
                    .width(Length::Fixed(state.dims.width as f32 * f))
                    .height(Length::Fixed(state.dims.height as f32 * f));
                // Undersized content anchors top-left inside a scrollable —
                // center it directly instead; only scroll when it overflows.
                match image::zoom_layout(state.dims, f, self.viewport) {
                    image::ZoomLayout::Centered => {
                        widget::container(img).center(Length::Fill).into()
                    }
                    image::ZoomLayout::Scrollable => widget::scrollable(img)
                        .id(image_scroll_id())
                        // Default direction is vertical-only, which clamps
                        // the child's width to the viewport — the image could
                        // never grow past the window width. Both axes must
                        // scroll for zoom-and-clip behavior.
                        .direction(cosmic::iced::widget::scrollable::Direction::Both {
                            vertical: Default::default(),
                            horizontal: Default::default(),
                        })
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into(),
                }
            }
        }
    }

    fn view_gcode(&self, state: &gcode::State) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let picture = widget::container(
            widget::image(&state.handle).content_fit(cosmic::iced::ContentFit::Contain),
        )
        .center(Length::Fill);
        let mut column = widget::column::with_capacity(2).push(picture);
        if !state.info.is_empty() {
            column = column.push(
                widget::container(widget::text::body(state.info.clone()))
                    .center_x(Length::Fill)
                    .padding(spacing.space_xs),
            );
        }
        column.width(Length::Fill).height(Length::Fill).into()
    }

    fn view_info(&self, data: &info::InfoData) -> Element<'_, Message> {
        let unset = || "—".to_string();
        let mut section = widget::settings::section();
        if let Some(problem) = data.problem {
            section = section.add(widget::settings::item_row(vec![
                widget::text(problem).into(),
            ]));
        }
        // A missing file has nothing more to say.
        if data.problem == Some(info::NOT_FOUND) {
            let column = widget::settings::view_column(vec![section.into()]);
            return widget::container(column).center(Length::Fill).into();
        }
        let section = section
            .add(widget::settings::item(
                "Name",
                widget::text(data.name.clone()),
            ))
            .add(widget::settings::item(
                "Type",
                widget::text(data.mime.clone()),
            ))
            .add(widget::settings::item(
                "Size",
                widget::text(data.size.map(info::human_size).unwrap_or_else(unset)),
            ))
            .add(widget::settings::item(
                "Modified",
                widget::text(data.modified.clone().unwrap_or_else(unset)),
            ))
            .add(widget::settings::item(
                "Path",
                widget::text(data.path.clone()),
            ));
        let column = widget::settings::view_column(vec![section.into()]);
        widget::container(column).center(Length::Fill).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic::iced::keyboard::{Key, key::Named};

    fn pressed(
        key: &str,
        code: keyboard::key::Code,
        modifiers: keyboard::Modifiers,
    ) -> Option<Message> {
        let key = match key {
            "F11" => Key::Named(Named::F11),
            "Escape" => Key::Named(Named::Escape),
            c => Key::Character(c.into()),
        };
        key_message(
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: keyboard::key::Physical::Code(code),
                location: keyboard::Location::Standard,
                modifiers,
                text: None,
                repeat: false,
            }),
            Status::Ignored,
            window::Id::RESERVED,
        )
    }

    #[test]
    fn ctrl_resize_keys_size_the_window_and_never_reach_the_viewer() {
        use keyboard::Modifiers as M;
        use keyboard::key::Code;
        let size = |m: Option<Message>| match m {
            Some(Message::WindowSizeKey(k)) => Some(k),
            _ => None,
        };
        assert_eq!(
            size(pressed("=", Code::Equal, M::CTRL)),
            Some(SizeKey::Grow)
        );
        assert_eq!(
            size(pressed("+", Code::Equal, M::CTRL | M::SHIFT)),
            Some(SizeKey::Grow)
        );
        assert_eq!(
            size(pressed("-", Code::Minus, M::CTRL)),
            Some(SizeKey::Shrink)
        );
        assert_eq!(
            size(pressed("0", Code::Digit0, M::CTRL)),
            Some(SizeKey::Reset)
        );
        // A layout whose keys there type other characters.
        assert_eq!(
            size(pressed("ß", Code::Minus, M::CTRL)),
            Some(SizeKey::Shrink)
        );
        assert!(pressed("f", Code::KeyF, M::CTRL).is_none());
        // Without Ctrl they stay the viewers' zoom keys.
        assert!(matches!(
            pressed("=", Code::Equal, M::empty()),
            Some(Message::ViewerKey('+'))
        ));
        assert!(matches!(
            pressed("-", Code::Minus, M::empty()),
            Some(Message::ViewerKey('-'))
        ));
    }

    #[test]
    fn f11_and_escape_have_their_own_messages() {
        use keyboard::key::Code;
        let none = keyboard::Modifiers::empty();
        assert!(matches!(
            pressed("F11", Code::F11, none),
            Some(Message::FullScreen)
        ));
        assert!(matches!(
            pressed("Escape", Code::Escape, none),
            Some(Message::Escape)
        ));
    }

    /// Writes an animated GIF of `frames` noise frames, each a different
    /// solid band color on top, large enough to cross the async threshold.
    fn write_large_animated_gif(path: &Path, frames: u32) {
        use ::image::codecs::gif::{GifEncoder, Repeat};
        use ::image::{Delay, Frame, Rgba, RgbaImage};
        let mut seed: u32 = 0x1234_5678;
        let mut encoder = GifEncoder::new(std::fs::File::create(path).unwrap());
        encoder.set_repeat(Repeat::Infinite).unwrap();
        for f in 0..frames {
            let img = RgbaImage::from_fn(700, 700, |_, y| {
                if y < 100 {
                    return Rgba([(f * 80) as u8, 0, 255 - (f * 80) as u8, 255]);
                }
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let v = (seed >> 24) as u8;
                Rgba([v, v, v, 255])
            });
            encoder
                .encode_frame(Frame::from_parts(
                    img,
                    0,
                    0,
                    Delay::from_numer_denom_ms(300, 1),
                ))
                .unwrap();
        }
    }

    #[test]
    fn large_animated_gif_loads_off_thread_and_keeps_its_frames() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large-animated.gif");
        write_large_animated_gif(&path, 3);
        assert!(path.metadata().unwrap().len() > image::DECODE_ASYNC_ABOVE);

        let registry = build_registry();
        assert!(matches!(
            choose(&path, &registry),
            ActiveViewer::ImageLoading(..)
        ));
        let Message::ImageDecoded(_, _, result) = decode_job(path.clone(), Default::default())
        else {
            panic!("decode job must answer with ImageDecoded");
        };
        match image_viewer(&path, result) {
            ActiveViewer::Anim { timeline, idx } => {
                assert_eq!(timeline.frames.len(), 3);
                assert_eq!(idx, 0);
            }
            _ => panic!("a large animated GIF must open in the animation viewer"),
        }
    }

    /// Opens `path` as the app would: the chosen viewer, after any
    /// background decode has landed.
    fn opened(path: &Path) -> ActiveViewer {
        let registry = build_registry();
        match choose(path, &registry) {
            ActiveViewer::ImageLoading(p, _, _) => {
                let Message::ImageDecoded(_, _, result) = decode_job(p.clone(), Default::default())
                else {
                    panic!("decode job must answer with ImageDecoded");
                };
                image_viewer(&p, result)
            }
            other => other,
        }
    }

    fn assets(name: &str, as_name: &str, dir: &Path) -> PathBuf {
        let to = dir.join(as_name);
        std::fs::copy(Path::new("assets").join(name), &to).unwrap();
        to
    }

    #[test]
    fn animated_webp_and_apng_open_as_animations() {
        let dir = tempfile::tempdir().unwrap();
        for (asset, name) in [
            ("test-anim.webp", "a.webp"),
            ("test-anim.apng", "a.png"),
            ("test-anim.apng", "a.apng"),
        ] {
            match opened(&assets(asset, name, dir.path())) {
                ActiveViewer::Anim { timeline, .. } => {
                    assert_eq!(timeline.frames.len(), 3, "{name}")
                }
                other => panic!("{name}: not an animation: {}", describe(&other)),
            }
        }
    }

    #[test]
    fn still_webp_and_png_stay_stills() {
        let dir = tempfile::tempdir().unwrap();
        let img = ::image::RgbaImage::from_pixel(8, 8, ::image::Rgba([1, 2, 3, 255]));
        for (name, fmt) in [
            ("s.webp", ::image::ImageFormat::WebP),
            ("s.png", ::image::ImageFormat::Png),
        ] {
            let p = dir.path().join(name);
            img.save_with_format(&p, fmt).unwrap();
            assert!(matches!(opened(&p), ActiveViewer::Image(_)), "{name}");
        }
    }

    #[test]
    fn jxl_opens_as_a_still_picture() {
        let dir = tempfile::tempdir().unwrap();
        match opened(&assets("test.jxl", "a.jxl", dir.path())) {
            ActiveViewer::Image(state) => {
                assert_eq!((state.dims.width, state.dims.height), (96, 64))
            }
            other => panic!("not a still: {}", describe(&other)),
        }
    }

    #[cfg(feature = "heic")]
    #[test]
    fn avif_opens_as_a_still_picture() {
        let dir = tempfile::tempdir().unwrap();
        match opened(&assets("test.avif", "a.avif", dir.path())) {
            ActiveViewer::Image(state) => {
                assert_eq!((state.dims.width, state.dims.height), (70, 46))
            }
            other => panic!("not a still: {}", describe(&other)),
        }
    }

    #[test]
    fn a_raw_files_header_size_does_not_size_the_window() {
        // A TIFF header like a camera RAW's, which describes a thumbnail.
        let dir = tempfile::tempdir().unwrap();
        let nef = dir.path().join("photo.nef");
        ::image::DynamicImage::new_rgb8(160, 120)
            .save_with_format(&nef, ::image::ImageFormat::Tiff)
            .unwrap();
        assert!(image::header_dimensions(&nef).is_some());
        let loading = choose(&nef, &build_registry());
        assert!(
            matches!(loading, ActiveViewer::ImageLoading(_, _, None)),
            "a RAW promises no size: {}",
            describe(&loading)
        );
        // Its kind's stand-in until the upright preview decodes.
        let (_, _, known) = content_size(&loading).unwrap();
        assert!(!known);
        // The same header read by the image viewer is the picture's size.
        let shown = image_loading(&nef, "image");
        let (content, _, known) = content_size(&shown).unwrap();
        assert!(known);
        assert_eq!(
            content,
            ContentSize::Pixels {
                width: 160,
                height: 120
            }
        );
    }

    #[test]
    fn svg_opens_as_a_drawing_and_raw_as_its_preview() {
        let dir = tempfile::tempdir().unwrap();
        let svg = dir.path().join("a.svg");
        std::fs::write(
            &svg,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"><rect width="30" height="20"/></svg>"##,
        )
        .unwrap();
        assert!(matches!(opened(&svg), ActiveViewer::Svg(_)));
        // The same drawing named .svgz-less but compressed is read too.
        let svgz = dir.path().join("a.svgz");
        {
            use std::io::Write;
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(&std::fs::read(&svg).unwrap()).unwrap();
            std::fs::write(&svgz, enc.finish().unwrap()).unwrap();
        }
        assert!(matches!(opened(&svgz), ActiveViewer::Svg(_)));

        let mut jpeg = Vec::new();
        ::image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode_image(&::image::RgbImage::from_pixel(
                24,
                16,
                ::image::Rgb([9, 9, 9]),
            ))
            .unwrap();
        let mut dng = b"II*\0\x08\0\0\0\x02\0".to_vec();
        for (tag, value) in [(0x0201u16, 38u32), (0x0202, jpeg.len() as u32)] {
            dng.extend_from_slice(&tag.to_le_bytes());
            dng.extend_from_slice(&4u16.to_le_bytes());
            dng.extend_from_slice(&1u32.to_le_bytes());
            dng.extend_from_slice(&value.to_le_bytes());
        }
        dng.extend_from_slice(&[0; 4]);
        dng.extend_from_slice(&jpeg);
        let p = dir.path().join("a.dng");
        std::fs::write(&p, dng).unwrap();
        match opened(&p) {
            ActiveViewer::Image(state) => {
                assert_eq!((state.dims.width, state.dims.height), (24, 16))
            }
            other => panic!("not a still: {}", describe(&other)),
        }
    }

    fn describe(v: &ActiveViewer) -> String {
        match v {
            ActiveViewer::Info(data) => format!("info card: {:?}", data.problem),
            _ => "another viewer".to_string(),
        }
    }

    #[test]
    fn mesh_result_from_an_earlier_visit_is_dropped() {
        use load::LoadGuard;
        let tri = || mesh::Loaded {
            mesh: mesh::Mesh {
                tris: vec![[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]],
            },
            note: None,
        };
        let big = Path::new("/models/big.step");
        // Open big.step: load 1 starts.
        let first = LoadGuard::default();
        let first_load = first.token();
        let mut active = ActiveViewer::MeshLoading(big.to_path_buf(), first);
        // Move to another file: load 1's guard drops and cancels it.
        release_viewer(&mut active);
        assert!(first_load.is_canceled());
        // Back to big.step: load 2 starts.
        let second = LoadGuard::default();
        let second_load = second.token();
        active = ActiveViewer::MeshLoading(big.to_path_buf(), second);

        // Load 1 reports its cancellation after load 2 began.
        apply_mesh_parsed(
            &mut active,
            Some(big),
            big,
            &first_load,
            Err("canceled".to_string()),
        );
        assert!(
            matches!(&active, ActiveViewer::MeshLoading(..)),
            "the stale result replaced the loading view"
        );
        assert!(!second_load.is_canceled(), "load 2 must keep running");
        // Load 1 could also have finished with a model; still not shown.
        apply_mesh_parsed(
            &mut active,
            Some(big),
            big,
            &first_load,
            Ok(mesh::Prepared::new(tri())),
        );
        assert!(matches!(&active, ActiveViewer::MeshLoading(..)));

        // Load 2's own result is shown.
        apply_mesh_parsed(
            &mut active,
            Some(big),
            big,
            &second_load,
            Ok(mesh::Prepared::new(tri())),
        );
        assert!(matches!(&active, ActiveViewer::Mesh(_)));
    }

    #[test]
    fn image_and_pdf_results_from_an_earlier_visit_are_stale() {
        let p = Path::new("/pics/a.png");
        let states: [fn(PathBuf, load::LoadGuard) -> ActiveViewer; 2] = [
            |p, g| ActiveViewer::ImageLoading(p, g, None),
            #[cfg(feature = "pdf")]
            ActiveViewer::PdfLoading,
            #[cfg(not(feature = "pdf"))]
            ActiveViewer::MeshLoading,
        ];
        for loading in states {
            let first = load::LoadGuard::default();
            let first_load = first.token();
            let mut active = loading(p.to_path_buf(), first);
            release_viewer(&mut active);
            let second = load::LoadGuard::default();
            let second_load = second.token();
            active = loading(p.to_path_buf(), second);
            assert!(!awaits(&active, Some(p), p, &first_load));
            assert!(awaits(&active, Some(p), p, &second_load));
            assert!(!awaits(
                &active,
                Some(Path::new("/pics/b.png")),
                p,
                &second_load
            ));
        }
    }

    #[test]
    fn office_files_go_to_the_office_viewer() {
        let registry = build_registry();
        let pick = |name: &str| {
            let path = Path::new("/docs").join(name);
            let mime = crate::filetype::detect(&path);
            registry.select(&mime, &path).map(|(id, _)| id)
        };
        for name in [
            "a.docx", "a.DOCX", "a.doc", "a.odt", "a.rtf", "a.pptx", "a.ppt", "a.odp", "a.xlsx",
            "a.xlsm", "a.xls", "a.ods",
        ] {
            assert_eq!(pick(name), Some("office"), "{name}");
        }
        // Other zip formats keep their own viewers.
        assert_eq!(pick("a.3mf"), Some("mesh"));
        assert_ne!(pick("a.zip"), Some("office"));
    }

    #[test]
    fn office_results_from_an_earlier_visit_or_another_file_are_stale() {
        let p = Path::new("/docs/a.docx");
        let earlier = office::State::new(p, office::Kind::Docx, None);
        let stale = earlier.guard.token();
        drop(earlier);
        let mut active =
            ActiveViewer::Office(Box::new(office::State::new(p, office::Kind::Docx, None)));
        let fresh = match &active {
            ActiveViewer::Office(s) => s.guard.token(),
            _ => unreachable!(),
        };
        assert!(awaiting_office(&mut active, Some(p), p, &stale).is_none());
        assert!(awaiting_office(&mut active, Some(Path::new("/docs/b.docx")), p, &fresh).is_none());
        let state = awaiting_office(&mut active, Some(p), p, &fresh).expect("awaited");
        state.loaded(Err("bad zip".to_string()));
        settle_office(&mut active);
        assert_eq!(card_line(&active), Some("File not found"));
    }

    #[test]
    fn mesh_result_for_another_file_is_dropped() {
        let guard = load::LoadGuard::default();
        let load = guard.token();
        let a = Path::new("/models/a.glb");
        let mut active = ActiveViewer::MeshLoading(a.to_path_buf(), guard);
        apply_mesh_parsed(
            &mut active,
            Some(Path::new("/models/b.glb")),
            a,
            &load,
            Err("x".to_string()),
        );
        assert!(matches!(&active, ActiveViewer::MeshLoading(..)));
        apply_mesh_parsed(&mut active, Some(a), a, &load, Err("x".to_string()));
        assert!(matches!(&active, ActiveViewer::Info(_)));
    }

    /// The line on the info card `active` shows; panics on any other view.
    fn card_line(active: &ActiveViewer) -> Option<&str> {
        match active {
            ActiveViewer::Info(data) => data.problem,
            _ => panic!("expected the info card"),
        }
    }

    #[test]
    fn broken_images_and_pdfs_say_they_could_not_be_opened() {
        let line = Some("This file could not be opened");
        let dir = tempfile::tempdir().unwrap();
        let registry = build_registry();
        let png = dir.path().join("broken.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nnot really").unwrap();
        assert_eq!(card_line(&choose(&png, &registry)), line, "png");
        let decoded = image_viewer(&png, Err("bad data".to_string()));
        assert_eq!(card_line(&decoded), line);
        #[cfg(feature = "heic")]
        {
            let heic = dir.path().join("broken.heic");
            std::fs::write(&heic, b"not a heic file").unwrap();
            assert_eq!(card_line(&choose(&heic, &registry)), line, "heic");
        }
        #[cfg(feature = "pdf")]
        {
            let pdf = dir.path().join("broken.pdf");
            std::fs::write(&pdf, b"%PDF-1.7 and nothing else").unwrap();
            let shown = pdf_viewer(pdf, Err("no pages".to_string()));
            assert_eq!(card_line(&shown), line);
        }
    }

    #[test]
    fn a_missing_file_is_opened_under_its_own_name() {
        let tmp = tempfile::tempdir().unwrap();
        let opening = Opening::new(Some(tmp.path().join("gone.pdf")));
        assert_eq!(window_title(opening.path.as_deref()), "gone.pdf");
        let ActiveViewer::Info(data) = opening.active else {
            panic!("a missing file must show the info card");
        };
        assert_eq!(data.problem, Some("File not found"));
    }

    #[test]
    fn window_title_prefers_file_name() {
        assert_eq!(
            window_title(Some(Path::new("/tmp/pics/colorful.png"))),
            "colorful.png"
        );
        assert_eq!(window_title(None), "Previewer");
        assert_eq!(window_title(Some(Path::new("/"))), "Previewer");
    }

    /// The file types the manual names, each with its viewer.
    #[test]
    fn every_type_in_the_manual_reaches_its_viewer() {
        let registry = build_registry();
        let types: &[(&str, &str)] = &[
            ("mesh", "stl 3mf gcode.3mf gltf glb obj ply"),
            #[cfg(feature = "step-occt")]
            ("mesh", "step stp"),
            ("gcode", "gcode gco bgcode"),
            (
                "image",
                "png jpg jpeg webp gif bmp tif tiff ico tga jxl hdr pbm pgm ppm",
            ),
            #[cfg(feature = "heic")]
            ("image", "heic heif avif"),
            ("svg", "svg svgz"),
            ("raw", "cr2 cr3 nef nrw arw sr2 srf orf rw2 raf dng pef srw"),
            #[cfg(feature = "pdf")]
            ("pdf", "pdf"),
            ("markdown", "md markdown"),
            ("text", "rs c py js sh toml yaml json txt log"),
            ("table", "csv tsv"),
            ("office", "xlsx xlsm xls ods docx doc odt rtf pptx ppt odp"),
            #[cfg(feature = "media")]
            ("media", "mp4 webm mkv mov avi mp3 ogg opus flac wav m4a"),
            ("font", "ttf otf ttc woff woff2"),
            ("archive", "zip 7z tar tar.gz tar.bz2 tar.xz tar.zst"),
        ];
        let dir = tempfile::tempdir().unwrap();
        for (viewer, extensions) in types {
            for ext in extensions.split(' ') {
                let path = dir.path().join(format!("a.{ext}"));
                std::fs::write(&path, "text\n").unwrap();
                let picked = registry.select(&crate::filetype::detect(&path), &path);
                assert_eq!(picked.map(|(id, _)| id), Some(*viewer), ".{ext}");
            }
        }
    }

    /// The service window must mirror the standalone window: same size,
    /// limits, and client-side decorations. libcosmic builds the
    /// standalone window settings with `decorations = !client_decorations`
    /// (app/settings.rs:86 defaults `client_decorations: true`, app/mod.rs:78
    /// negates it), so standalone windows are CSD (`decorations == false`)
    /// with a client-drawn header bar — the service window matches that,
    /// and its `view_window` header bar supplies the title/drag chrome.
    /// The service window's backing must be opaque regardless of the user's
    /// window-transparency (frosted) setting: `Container::WindowBackground`
    /// resolves to the theme's translucent `transparent_background` base
    /// when that setting is on, and the daemon-mode service window never
    /// receives compositor blur (libcosmic only blurs the main window), so
    /// the CPU-rendered ARGB surface would show the desktop through.
    #[test]
    fn service_window_backing_is_opaque_even_when_theme_transparency_is_on() {
        use cosmic::iced::widget::container::Catalog;

        let theme = cosmic::theme::Theme {
            transparent: true,
            ..std::default::Default::default()
        };

        let opaque = theme.style(&service_window_backing()).background;
        let see_through = theme
            .style(&cosmic::theme::Container::WindowBackground)
            .background;

        let expected = cosmic::iced::Background::Color(cosmic::iced::Color::from(
            theme.cosmic().background(false).base,
        ));
        assert_eq!(opaque, Some(expected));
        // Pin the user-visible bug this guards against: the stock class
        // would paint the translucent base instead.
        assert_ne!(opaque, see_through);
        assert_ne!(
            theme.cosmic().background(true).base.alpha,
            1.0,
            "default theme's transparent background must be translucent"
        );
    }

    #[cfg(feature = "media")]
    fn media_fixture(name: &str) -> PathBuf {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join(name);
        assert!(p.exists(), "missing fixture {}", p.display());
        p
    }

    #[cfg(feature = "media")]
    fn active_name(active: &ActiveViewer) -> &'static str {
        match active {
            ActiveViewer::Media(_) => "media",
            ActiveViewer::Info(_) => "info",
            _ => "other",
        }
    }

    #[cfg(feature = "media")]
    fn media_pipeline(active: &ActiveViewer) -> gstreamer::glib::WeakRef<gstreamer::Element> {
        match active {
            ActiveViewer::Media(player) => player.pipeline_handle(),
            other => panic!("expected media viewer, got {}", active_name(other)),
        }
    }

    #[cfg(feature = "media")]
    #[test]
    fn media_files_open_in_the_media_viewer() {
        let registry = build_registry();
        for name in ["test-video.webm", "test-audio.ogg", "test-audio-art.mp3"] {
            let active = choose(&media_fixture(name), &registry);
            assert_eq!(active_name(&active), "media", "{name}");
        }
    }

    #[cfg(feature = "media")]
    #[test]
    fn navigating_away_stops_the_playing_pipeline() {
        use gstreamer::prelude::*;
        let registry = build_registry();
        let mut active = choose(&media_fixture("test-audio-art.mp3"), &registry);
        let pipeline = media_pipeline(&active).upgrade().expect("pipeline");
        assert_ne!(pipeline.current_state(), gstreamer::State::Null);
        switch_viewer(
            &mut active,
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"),
            &registry,
        );
        assert_eq!(pipeline.current_state(), gstreamer::State::Null);
        assert_ne!(active_name(&active), "media");
    }

    #[cfg(feature = "media")]
    #[test]
    fn switching_media_to_media_stops_the_first() {
        use gstreamer::prelude::*;
        let registry = build_registry();
        let mut active = choose(&media_fixture("test-audio-art.mp3"), &registry);
        let first = media_pipeline(&active).upgrade().expect("pipeline");
        // The first player must be stopped before the second one opens.
        replace_viewer(&mut active, || {
            assert_eq!(first.current_state(), gstreamer::State::Null);
            choose(&media_fixture("test-audio.ogg"), &registry)
        });
        let second = media_pipeline(&active).upgrade().expect("second pipeline");
        assert_ne!(second.current_state(), gstreamer::State::Null);
    }

    #[cfg(feature = "media")]
    #[test]
    fn closing_stops_the_playing_pipeline() {
        use gstreamer::prelude::*;
        let registry = build_registry();
        let mut active = choose(&media_fixture("test-video.webm"), &registry);
        let pipeline = media_pipeline(&active).upgrade().expect("pipeline");
        release_viewer(&mut active);
        assert_eq!(pipeline.current_state(), gstreamer::State::Null);
    }

    #[cfg(feature = "media")]
    #[test]
    fn undecodable_media_falls_back_to_info_card_with_reason() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("broken.mp4");
        std::fs::write(&bad, b"not really a video").unwrap();
        let registry = build_registry();
        let mut active = choose(&bad, &registry);
        // A bad file opens fine and fails during playback, on a tick.
        let start = std::time::Instant::now();
        while matches!(active, ActiveViewer::Media(_)) {
            poll_media(&mut active, &bad);
            assert!(start.elapsed().as_secs() < 10, "no error surfaced");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        match active {
            ActiveViewer::Info(data) => assert!(data.problem.is_some()),
            other => panic!("expected info, got {}", active_name(&other)),
        }
    }

    #[cfg(not(feature = "media"))]
    #[test]
    fn media_types_fall_back_to_info_card_without_the_feature() {
        let dir = tempfile::tempdir().unwrap();
        let registry = build_registry();
        for name in ["clip.mp4", "song.mp3", "clip.webm", "tune.ogg"] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"x").unwrap();
            assert!(
                matches!(choose(&path, &registry), ActiveViewer::Info(_)),
                "{name}"
            );
        }
    }

    #[test]
    fn dbus_window_settings_mirror_standalone_csd() {
        let size = cosmic::iced::Size::new(1024.0, 700.0);
        let settings = dbus_window_settings(size);
        assert!(!settings.decorations);
        assert_eq!(settings.size, size);
        assert_eq!(
            settings.min_size,
            Some(cosmic::iced::Size::new(360.0, 180.0))
        );
        assert_eq!(settings.max_size, Some(window_fit::MAX_WINDOW));
        #[cfg(target_os = "linux")]
        assert_eq!(
            settings.platform_specific.application_id,
            "io.github.prestonbrown.cosmic-ext-previewer"
        );
    }

    fn windowless_app() -> App {
        let flags = Flags {
            opening: Opening::new(None),
            dbus_service: true,
            quick_preview: false,
        };
        App::init(cosmic::app::Core::default(), flags).0
    }

    #[test]
    fn a_file_chosen_on_the_start_window_is_shown_there() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.txt");
        std::fs::write(&file, "hello").unwrap();
        let flags = Flags {
            opening: Opening::new(None),
            dbus_service: false,
            quick_preview: false,
        };
        let mut app = App::init(cosmic::app::Core::default(), flags).0;
        assert!(matches!(app.active, ActiveViewer::Start));
        let _ = app.update(Message::OpenPaths(Vec::new()));
        assert!(matches!(app.active, ActiveViewer::Start));
        let _ = app.update(Message::OpenPaths(vec![file.clone()]));
        assert!(matches!(app.active, ActiveViewer::Text(_)));
        assert_eq!(app.path, Some(file.canonicalize().unwrap()));
    }

    #[test]
    fn the_service_ignores_opening_from_the_window() {
        let mut app = windowless_app();
        let _ = app.update(Message::OpenPaths(vec![PathBuf::from("/nonexistent")]));
        assert_eq!(app.path, None);
    }

    #[test]
    fn a_drawer_entry_opens_its_page_and_closes_it_again() {
        let mut app = windowless_app();
        for page in [Drawer::About, Drawer::Shortcuts] {
            assert!(app.context_drawer().is_none());
            let _ = app.update(Message::ToggleMenu);
            let _ = app.update(Message::ToggleDrawer(page));
            assert!(!app.menu_open);
            assert_eq!(app.drawer, Some(page));
            assert!(app.context_drawer().is_some());
            let _ = app.update(Message::ToggleDrawer(page));
            assert!(app.context_drawer().is_none());
            assert!(!app.core.window.show_context);
        }
        let _ = app.update(Message::ToggleDrawer(Drawer::About));
        let _ = app.update(Message::ToggleDrawer(Drawer::Shortcuts));
        assert_eq!(app.drawer, Some(Drawer::Shortcuts));
    }

    #[test]
    fn escape_closes_the_menu_then_the_drawer_before_the_window() {
        let mut app = windowless_app();
        let _ = app.update(Message::ToggleDrawer(Drawer::About));
        let _ = app.update(Message::ToggleMenu);
        let _ = app.update(Message::Escape);
        assert!(!app.menu_open);
        assert_eq!(app.drawer, Some(Drawer::About));
        let _ = app.update(Message::Escape);
        assert_eq!(app.drawer, None);
    }

    #[test]
    fn the_floating_preview_has_no_drawer() {
        let mut app = windowless_app();
        app.overlay = true;
        let _ = app.update(Message::ToggleDrawer(Drawer::Shortcuts));
        assert!(app.context_drawer().is_none());
    }
}
