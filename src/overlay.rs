// SPDX-License-Identifier: GPL-3.0-only

//! The preview window as a layer-shell overlay, where the compositor offers
//! `zwlr_layer_shell_v1` (COSMIC does, to unsandboxed clients). An overlay
//! with no anchor is centered on the free area of its output by the
//! compositor, and centered again whenever its size changes, so each file's
//! window sits in the middle of the screen as Quick Look's does. The app
//! sizes it itself and offers its own edge drags and resize keys.
//!
//! An overlay has no task-list or Alt+Tab entry and cannot be moved; it
//! opens on the output the user is working on. Elsewhere (other desktops,
//! X11, a Flatpak sandbox on COSMIC, which is not offered layer-shell) the
//! preview is an ordinary window.

use crate::app::Message;
use cosmic::app::Task;
use cosmic::iced::Limits;
use cosmic::iced::Size;
use cosmic::iced::platform_specific::runtime::wayland::layer_surface::{
    IcedMargin, IcedOutput, SctkLayerSurfaceSettings,
};
use cosmic::iced::platform_specific::shell::commands::layer_surface::{
    self, Anchor, KeyboardInteractivity, Layer,
};
use cosmic::iced::window;
use std::sync::OnceLock;

/// Set to `0` to show the preview as an ordinary window even where
/// layer-shell is offered.
pub const ENV: &str = "COSMIC_EXT_PREVIEWER_OVERLAY";

/// Whether previews open as overlays: on a COSMIC Wayland session whose
/// compositor offers layer-shell to this process, unless [`ENV`] is `0`.
/// Other compositors with layer-shell get an ordinary window.
pub fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let wanted = std::env::var(ENV).map_or(true, |v| v != "0");
        let cosmic = on_cosmic(std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref());
        let offered = wanted && cosmic && crate::wayland_session() && offers_layer_shell();
        crate::trace(
            "window",
            &format!("overlay {}", if offered { "on" } else { "off" }),
        );
        offered
    })
}

/// Whether `XDG_CURRENT_DESKTOP` (a colon-separated list) names COSMIC.
pub(crate) fn on_cosmic(desktop: Option<&str>) -> bool {
    desktop.is_some_and(|list| list.split(':').any(|d| d.eq_ignore_ascii_case("COSMIC")))
}

/// Whether the compositor lists the layer-shell global to this client. A
/// sandboxed client (COSMIC hides it from any security context but its
/// panel's) does not see it.
fn offers_layer_shell() -> bool {
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch, QueueHandle};

    struct Globals;
    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Globals {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    let Ok(connection) = Connection::connect_to_env() else {
        return false;
    };
    let Ok((globals, _queue)) = registry_queue_init::<Globals>(&connection) else {
        return false;
    };
    globals.contents().with_list(|list| {
        list.iter()
            .any(|global| global.interface == "zwlr_layer_shell_v1")
    })
}

/// A size in the backend's logical units, which do not include the app's
/// own scale.
fn backend(size: Size, app_scale: f32) -> (u32, u32) {
    let units = |v: f32| (v * app_scale).round().max(1.0) as u32;
    (units(size.width), units(size.height))
}

/// Opens the overlay `id` at `size` on the output the user is working on,
/// above ordinary windows. It takes the keyboard when it opens and gives it
/// up when the user clicks another window.
pub fn open(id: window::Id, size: Size, app_scale: f32) -> Task<Message> {
    let (width, height) = backend(size, app_scale);
    layer_surface::get_layer_surface(SctkLayerSurfaceSettings {
        id,
        layer: Layer::Top,
        keyboard_interactivity: KeyboardInteractivity::OnDemand,
        input_zone: None,
        anchor: Anchor::empty(),
        output: IcedOutput::Active,
        namespace: crate::APP_ID.to_string(),
        margin: IcedMargin::default(),
        size: Some((Some(width), Some(height))),
        exclusive_zone: 0,
        size_limits: Limits::NONE,
    })
}

/// Opens `id`, an invisible surface stretched over the free area of the
/// output the user is working on: its size, which the app learns when it
/// opens, is the room the overlay has. It sits below every window, takes no
/// input and draws nothing.
pub fn measure(id: window::Id) -> Task<Message> {
    layer_surface::get_layer_surface(SctkLayerSurfaceSettings {
        id,
        layer: Layer::Background,
        keyboard_interactivity: KeyboardInteractivity::None,
        input_zone: Some(Vec::new()),
        anchor: Anchor::all(),
        output: IcedOutput::Active,
        namespace: format!("{}.measure", crate::APP_ID),
        margin: IcedMargin::default(),
        size: Some((None, None)),
        exclusive_zone: 0,
        size_limits: Limits::NONE,
    })
}

/// Resizes the overlay; the compositor keeps it centered.
pub fn resize(id: window::Id, size: Size, app_scale: f32) -> Task<Message> {
    let (width, height) = backend(size, app_scale);
    layer_surface::set_size(id, Some(width), Some(height))
}

/// Spreads the overlay over `area`, the free area the measuring surface
/// found. (The backend takes a size asked for as the surface's size at
/// once, so it is never asked for more.)
pub fn spread(id: window::Id, area: Size, app_scale: f32) -> Task<Message> {
    resize(id, area, app_scale)
}

/// Covers the whole output, panels included, or goes back to a centered
/// overlay of `size`.
pub fn full_screen(id: window::Id, on: bool, size: Size, app_scale: f32) -> Task<Message> {
    if on {
        // No size: anchored to every edge, the overlay takes the output's.
        // (The size request is also what gets the change committed.)
        Task::batch([
            layer_surface::set_exclusive_zone(id, -1),
            layer_surface::set_anchor(id, Anchor::all()),
            layer_surface::set_size(id, None, None),
        ])
    } else {
        Task::batch([
            layer_surface::set_exclusive_zone(id, 0),
            layer_surface::set_anchor(id, Anchor::empty()),
            resize(id, size, app_scale),
        ])
    }
}

/// Closes the overlay (or the measuring surface).
pub fn close(id: window::Id) -> Task<Message> {
    layer_surface::destroy_layer_surface(id)
}

#[cfg(test)]
mod tests {
    use super::on_cosmic;

    #[test]
    fn only_a_desktop_list_naming_cosmic_is_cosmic() {
        assert!(on_cosmic(Some("COSMIC")));
        assert!(on_cosmic(Some("pop:COSMIC")));
        assert!(on_cosmic(Some("cosmic")));
        assert!(!on_cosmic(Some("KDE")));
        assert!(!on_cosmic(Some("GNOME:ubuntu")));
        assert!(!on_cosmic(Some("NOTCOSMIC")));
        assert!(!on_cosmic(Some("")));
        assert!(!on_cosmic(None));
    }
}
