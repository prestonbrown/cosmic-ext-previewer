//! The state of the window, which is shared with the event-loop.

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use ahash::HashSet;
use dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize, Size};
use sctk::compositor::{CompositorState, Region, SurfaceData, SurfaceDataExt};
use sctk::globals::GlobalData;
use sctk::reexports::client::backend::ObjectId;
use sctk::reexports::client::protocol::wl_seat::WlSeat;
use sctk::reexports::client::protocol::wl_shm::WlShm;
use sctk::reexports::client::protocol::wl_surface::WlSurface;
use sctk::reexports::client::{Proxy, QueueHandle};
use sctk::reexports::csd_frame::{
    DecorationsFrame, FrameAction, FrameClick, ResizeEdge, WindowState as XdgWindowState,
};
use sctk::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use sctk::reexports::protocols::wp::text_input::zv3::client::zwp_text_input_v3::ZwpTextInputV3;
use sctk::reexports::protocols::wp::viewporter::client::wp_viewport::WpViewport;
use sctk::reexports::protocols::xdg::shell::client::xdg_toplevel::ResizeEdge as XdgResizeEdge;
use sctk::seat::pointer::{PointerDataExt, ThemedPointer};
use sctk::shell::WaylandSurface;
use sctk::shell::xdg::XdgSurface;
use sctk::shell::xdg::window::{DecorationMode, Window, WindowConfigure};
use sctk::shm::Shm;
use sctk::shm::slot::SlotPool;
use sctk::subcompositor::SubcompositorState;
use tracing::{info, warn};
use wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1;
use winit_core::cursor::{CursorIcon, CustomCursor as CoreCustomCursor};
use winit_core::error::{NotSupportedError, RequestError};
use winit_core::window::{
    CursorGrabMode, ImeCapabilities, ImeRequest, ImeRequestError, ResizeDirection, Theme, WindowId,
};

use crate::event_loop::OwnedDisplayHandle;
use crate::logical_to_physical_rounded;
use crate::seat::{
    PointerConstraintsState, TextInputClientState, WinitPointerData, WinitPointerDataExt,
    ZwpTextInputV3Ext,
};
use crate::state::{WindowCompositorUpdate, WinitState};
use crate::types::bgr_effects::{BgrEffectManager, SurfaceBlurEffect};
use crate::types::cursor::{CustomCursor, SelectedCursor, WaylandCustomCursor};
use crate::types::xdg_toplevel_icon_manager::ToplevelIcon;

#[cfg(feature = "sctk-adwaita")]
pub type WinitFrame = sctk_adwaita::AdwaitaFrame<WinitState>;
#[cfg(not(feature = "sctk-adwaita"))]
pub type WinitFrame = sctk::shell::xdg::fallback_frame::FallbackFrame<WinitState>;

// Minimum window surface size.
const MIN_WINDOW_SIZE: LogicalSize<u32> = LogicalSize::new(2, 1);

/// The state of the window which is being updated from the [`WinitState`].
#[derive(Debug)]
pub struct WindowState {
    /// The connection to Wayland server.
    pub handle: Arc<OwnedDisplayHandle>,

    /// The `Shm` to set cursor.
    pub shm: WlShm,

    /// The last received configure.
    pub last_configure: Option<WindowConfigure>,

    /// The pointers observed on the window.
    pub pointers: Vec<Weak<ThemedPointer<WinitPointerData>>>,

    selected_cursor: SelectedCursor,

    /// Whether the cursor is visible.
    pub cursor_visible: bool,

    /// Pointer constraints to lock/confine pointer.
    pub pointer_constraints: Option<Arc<PointerConstraintsState>>,

    /// Queue handle.
    pub queue_handle: QueueHandle<WinitState>,

    /// Theme variant.
    theme: Option<Theme>,

    /// The current window title.
    title: String,

    /// Xdg toplevel icon manager to request icon setting.
    xdg_toplevel_icon_manager: Option<XdgToplevelIconManagerV1>,

    /// The current window toplevel icon
    toplevel_icon: Option<ToplevelIcon>,

    /// A shared pool where to allocate images (used for window icons and custom cursors)
    image_pool: Arc<Mutex<SlotPool>>,

    /// Whether the frame is resizable.
    resizable: bool,

    // NOTE: we can't use simple counter, since it's racy when seat getting destroyed and new
    // is created, since add/removed stuff could be delivered a bit out of order.
    /// Seats that has keyboard focus on that window.
    seat_focus: HashSet<ObjectId>,

    /// The scale factor of the window.
    scale_factor: f64,

    /// Whether the window is transparent.
    transparent: bool,

    /// The state of the compositor to create WlRegions.
    compositor: Arc<CompositorState>,

    /// The current cursor grabbing mode.
    cursor_grab_mode: GrabState,

    /// The input method properties provided by the application to the IME.
    ///
    /// This state is cached here so that the window can automatically send the state to the IME as
    /// soon as it becomes available without application involvement.
    text_input_state: Option<TextInputClientState>,

    /// The text inputs observed on the window.
    text_inputs: Vec<ZwpTextInputV3>,

    /// The surface size of the window, as in without client side decorations.
    size: LogicalSize<u32>,

    /// Whether the CSD fail to create, so we don't try to create them on each iteration.
    csd_fails: bool,

    /// Whether we should decorate the frame.
    decorate: bool,

    /// Whether we should tell the compositor that we prefer drawing decorations ourself.
    prefer_csd: bool,

    /// Min size.
    min_surface_size: LogicalSize<u32>,
    max_surface_size: Option<LogicalSize<u32>>,

    /// The size of the window when no states were applied to it. The primary use for it
    /// is to fallback to original window size, before it was maximized, if the compositor
    /// sends `None` for the new size in the configure.
    stateless_size: LogicalSize<u32>,

    /// Who sizes the window: the client and the user, or the compositor's
    /// layout. See [`Sizing`].
    sizing: Sizing,

    /// Initial window size provided by the user. Removed on the first
    /// configure.
    initial_size: Option<Size>,

    /// The state of the frame callback.
    frame_callback_state: FrameCallbackState,

    viewport: Option<WpViewport>,
    fractional_scale: Option<WpFractionalScaleV1>,
    blur: Option<SurfaceBlurEffect>,
    blur_manager: Option<BgrEffectManager>,

    /// Whether the client side decorations have pending move operations.
    ///
    /// The value is the serial of the event triggered moved.
    has_pending_move: Option<u32>,

    /// The underlying SCTK window.
    pub window: Window,

    // NOTE: The spec says that destroying parent(`window` in our case), will unmap the
    // subsurfaces. Thus to achieve atomic unmap of the client, drop the decorations
    // frame after the `window` is dropped. To achieve that we rely on rust's struct
    // field drop order guarantees.
    /// The window frame, which is created from the configure request.
    frame: Option<WinitFrame>,
}

impl WindowState {
    /// Create new window state.
    pub fn new(
        handle: Arc<OwnedDisplayHandle>,
        queue_handle: &QueueHandle<WinitState>,
        winit_state: &WinitState,
        initial_size: Size,
        window: Window,
        theme: Option<Theme>,
        prefer_csd: bool,
    ) -> Self {
        let compositor = winit_state.compositor_state.clone();
        let pointer_constraints = winit_state.pointer_constraints.clone();
        let viewport = winit_state
            .viewporter_state
            .as_ref()
            .map(|state| state.get_viewport(window.wl_surface(), queue_handle));
        let fractional_scale = winit_state
            .fractional_scaling_manager
            .as_ref()
            .map(|fsm| fsm.fractional_scaling(window.wl_surface(), queue_handle));

        let xdg_toplevel_icon_manager = winit_state
            .xdg_toplevel_icon_manager
            .as_ref()
            .map(|toplevel_icon_manager_state| toplevel_icon_manager_state.global().clone());

        Self {
            toplevel_icon: None,
            xdg_toplevel_icon_manager,
            blur: None,
            blur_manager: winit_state.blur_manager.clone(),
            compositor,
            handle,
            csd_fails: false,
            cursor_grab_mode: GrabState::new(),
            selected_cursor: Default::default(),
            cursor_visible: true,
            decorate: true,
            prefer_csd,
            fractional_scale,
            frame: None,
            frame_callback_state: FrameCallbackState::None,
            seat_focus: Default::default(),
            has_pending_move: None,
            text_input_state: None,
            last_configure: None,
            max_surface_size: None,
            min_surface_size: MIN_WINDOW_SIZE,
            pointer_constraints,
            pointers: Default::default(),
            queue_handle: queue_handle.clone(),
            resizable: true,
            scale_factor: 1.,
            shm: winit_state.shm.wl_shm().clone(),
            image_pool: winit_state.image_pool.clone(),
            size: initial_size.to_logical(1.),
            stateless_size: initial_size.to_logical(1.),
            sizing: Sizing::default(),
            initial_size: Some(initial_size),
            text_inputs: Vec::new(),
            theme,
            title: String::default(),
            transparent: false,
            viewport,
            window,
        }
    }

    /// Apply closure on the given pointer.
    fn apply_on_pointer<F: FnMut(&ThemedPointer<WinitPointerData>, &WinitPointerData)>(
        &self,
        mut callback: F,
    ) {
        self.pointers.iter().filter_map(Weak::upgrade).for_each(|pointer| {
            let data = pointer.pointer().winit_data();
            callback(pointer.as_ref(), data);
        })
    }

    /// Get the current state of the frame callback.
    pub fn frame_callback_state(&self) -> FrameCallbackState {
        self.frame_callback_state
    }

    /// The frame callback was received, but not yet sent to the user.
    pub fn frame_callback_received(&mut self) {
        self.frame_callback_state = FrameCallbackState::Received;
    }

    /// Reset the frame callbacks state.
    pub fn frame_callback_reset(&mut self) {
        self.frame_callback_state = FrameCallbackState::None;
    }

    /// Request a frame callback if we don't have one for this window in flight.
    pub fn request_frame_callback(&mut self) {
        let surface = self.window.wl_surface();
        match self.frame_callback_state {
            FrameCallbackState::None | FrameCallbackState::Received => {
                self.frame_callback_state = FrameCallbackState::Requested;
                surface.frame(&self.queue_handle, surface.clone());
            },
            FrameCallbackState::Requested => (),
        }
    }

    pub fn configure(
        &mut self,
        configure: WindowConfigure,
        shm: &Shm,
        subcompositor: &Option<Arc<SubcompositorState>>,
    ) -> bool {
        // NOTE: when using fractional scaling or wl_compositor@v6 the scaling
        // should be delivered before the first configure, thus apply it to
        // properly scale the physical sizes provided by the users.
        if let Some(initial_size) = self.initial_size.take() {
            self.size = initial_size.to_logical(self.scale_factor());
            self.stateless_size = self.size;
        }

        if let Some(subcompositor) = subcompositor.as_ref().filter(|_| {
            configure.decoration_mode == DecorationMode::Client
                && self.frame.is_none()
                && !self.csd_fails
        }) {
            match WinitFrame::new(
                &self.window,
                shm,
                #[cfg(feature = "sctk-adwaita")]
                self.compositor.clone(),
                subcompositor.clone(),
                self.queue_handle.clone(),
                #[cfg(feature = "sctk-adwaita")]
                create_sctk_adwaita_config(self.theme),
            ) {
                Ok(mut frame) => {
                    frame.set_title(&self.title);
                    frame.set_scaling_factor(self.scale_factor);
                    // Hide the frame if we were asked to not decorate.
                    frame.set_hidden(!self.decorate);
                    self.frame = Some(frame);
                },
                Err(err) => {
                    warn!("Failed to create client side decorations frame: {err}");
                    self.csd_fails = true;
                },
            }
        } else if configure.decoration_mode == DecorationMode::Server {
            // Drop the frame for server side decorations to save resources.
            self.frame = None;
        }

        let stateless = Self::is_stateless(&configure);

        let (mut new_size, constrain) = if let Some(frame) = self.frame.as_mut() {
            // Configure the window states.
            frame.update_state(configure.state);

            match configure.new_size {
                (Some(width), Some(height)) => {
                    let (width, height) = frame.subtract_borders(width, height);
                    let width = width.map(|w| w.get()).unwrap_or(1);
                    let height = height.map(|h| h.get()).unwrap_or(1);
                    ((width, height).into(), false)
                },
                (..) if stateless => (self.stateless_size, true),
                _ => (self.size, true),
            }
        } else {
            match configure.new_size {
                (Some(width), Some(height)) => ((width.get(), height.get()).into(), false),
                _ if stateless => (self.stateless_size, true),
                _ => (self.size, true),
            }
        };

        // Apply configure bounds only when compositor let the user decide what size to pick.
        if constrain {
            let bounds = self.surface_size_bounds(&configure);
            new_size.width =
                bounds.0.map(|bound_w| new_size.width.min(bound_w.get())).unwrap_or(new_size.width);
            new_size.height = bounds
                .1
                .map(|bound_h| new_size.height.min(bound_h.get()))
                .unwrap_or(new_size.height);
        }

        let new_state = configure.state;
        let old_state = self.last_configure.as_ref().map(|configure| configure.state);

        let state_change_requires_resize = old_state
            .map(|old_state| {
                !old_state
                    .symmetric_difference(new_state)
                    .difference(XdgWindowState::ACTIVATED | XdgWindowState::SUSPENDED)
                    .is_empty()
            })
            // NOTE: `None` is present for the initial configure, thus we must always resize.
            .unwrap_or(true);

        let bounds = match self.surface_size_bounds(&configure) {
            (Some(w), Some(h)) => Some(LogicalSize::new(w.get(), h.get())),
            _ => None,
        };
        let sized = Configure {
            size: (!constrain).then_some(new_size),
            resizing: configure.is_resizing(),
            held: configure.is_maximized() || configure.is_fullscreen(),
            bounds,
        };
        crate::USER_SIZED.store(self.sizing.by_user(&sized), std::sync::atomic::Ordering::Relaxed);
        let (sizing, keep) = std::mem::take(&mut self.sizing).configured(sized, new_size);
        self.sizing = sizing;
        if keep {
            new_size = self.size;
        }

        // NOTE: Set the configure before doing a resize, since we query it during it.
        self.last_configure = Some(configure);

        if state_change_requires_resize || new_size != self.surface_size() {
            self.resize(new_size);
            true
        } else {
            false
        }
    }

    /// Compute the bounds for the surface size of the surface.
    fn surface_size_bounds(
        &self,
        configure: &WindowConfigure,
    ) -> (Option<NonZeroU32>, Option<NonZeroU32>) {
        let configure_bounds = match configure.suggested_bounds {
            Some((width, height)) => (NonZeroU32::new(width), NonZeroU32::new(height)),
            None => (None, None),
        };

        if let Some(frame) = self.frame.as_ref() {
            let (width, height) = frame.subtract_borders(
                configure_bounds.0.unwrap_or(NonZeroU32::new(1).unwrap()),
                configure_bounds.1.unwrap_or(NonZeroU32::new(1).unwrap()),
            );
            (configure_bounds.0.and(width), configure_bounds.1.and(height))
        } else {
            configure_bounds
        }
    }

    #[inline]
    fn is_stateless(configure: &WindowConfigure) -> bool {
        !(configure.is_maximized() || configure.is_fullscreen() || configure.is_tiled())
    }

    /// Start interacting drag resize.
    pub fn drag_resize_window(&self, direction: ResizeDirection) -> Result<(), RequestError> {
        let xdg_toplevel = self.window.xdg_toplevel();

        // TODO(kchibisov) handle touch serials.
        self.apply_on_pointer(|_, data| {
            let serial = data.latest_button_serial();
            let seat = data.seat();
            xdg_toplevel.resize(seat, serial, resize_direction_to_xdg(direction));
        });

        Ok(())
    }

    /// Start the window drag.
    pub fn drag_window(&self) -> Result<(), RequestError> {
        let xdg_toplevel = self.window.xdg_toplevel();
        // TODO(kchibisov) handle touch serials.
        self.apply_on_pointer(|_, data| {
            let serial = data.latest_button_serial();
            let seat = data.seat();
            xdg_toplevel._move(seat, serial);
        });

        Ok(())
    }

    /// Tells whether the window should be closed.
    #[allow(clippy::too_many_arguments)]
    pub fn frame_click(
        &mut self,
        click: FrameClick,
        pressed: bool,
        seat: &WlSeat,
        serial: u32,
        timestamp: Duration,
        window_id: WindowId,
        updates: &mut Vec<WindowCompositorUpdate>,
    ) -> Option<bool> {
        match self.frame.as_mut()?.on_click(timestamp, click, pressed)? {
            FrameAction::Minimize => self.window.set_minimized(),
            FrameAction::Maximize => self.window.set_maximized(),
            FrameAction::UnMaximize => self.window.unset_maximized(),
            FrameAction::Close => WinitState::queue_close(updates, window_id),
            FrameAction::Move => self.has_pending_move = Some(serial),
            FrameAction::Resize(edge) => {
                let edge = match edge {
                    ResizeEdge::None => XdgResizeEdge::None,
                    ResizeEdge::Top => XdgResizeEdge::Top,
                    ResizeEdge::Bottom => XdgResizeEdge::Bottom,
                    ResizeEdge::Left => XdgResizeEdge::Left,
                    ResizeEdge::TopLeft => XdgResizeEdge::TopLeft,
                    ResizeEdge::BottomLeft => XdgResizeEdge::BottomLeft,
                    ResizeEdge::Right => XdgResizeEdge::Right,
                    ResizeEdge::TopRight => XdgResizeEdge::TopRight,
                    ResizeEdge::BottomRight => XdgResizeEdge::BottomRight,
                    _ => return None,
                };
                self.window.resize(seat, serial, edge);
            },
            FrameAction::ShowMenu(x, y) => self.window.show_window_menu(seat, serial, (x, y)),
            _ => (),
        };

        Some(false)
    }

    pub fn frame_point_left(&mut self) {
        if let Some(frame) = self.frame.as_mut() {
            frame.click_point_left();
        }
    }

    // Move the point over decorations.
    pub fn frame_point_moved(
        &mut self,
        seat: &WlSeat,
        surface: &WlSurface,
        timestamp: Duration,
        x: f64,
        y: f64,
    ) -> Option<CursorIcon> {
        // Take the serial if we had any, so it doesn't stick around.
        let serial = self.has_pending_move.take();

        if let Some(frame) = self.frame.as_mut() {
            let cursor = frame.click_point_moved(timestamp, &surface.id(), x, y);
            // If we have a cursor change, that means that cursor is over the decorations,
            // so try to apply move.
            if let Some(serial) = cursor.is_some().then_some(serial).flatten() {
                self.window.move_(seat, serial);
                None
            } else {
                cursor
            }
        } else {
            None
        }
    }

    /// Get the stored resizable state.
    #[inline]
    pub fn resizable(&self) -> bool {
        self.resizable
    }

    /// Set the resizable state on the window.
    ///
    /// Returns `true` when the state was applied.
    #[inline]
    pub fn set_resizable(&mut self, resizable: bool) -> bool {
        if self.resizable == resizable {
            return false;
        }

        self.resizable = resizable;
        if resizable {
            // Restore min/max sizes of the window.
            self.reload_min_max_hints();
        } else {
            self.set_min_surface_size(Some(self.size));
            self.set_max_surface_size(Some(self.size));
        }

        // Reload the state on the frame as well.
        if let Some(frame) = self.frame.as_mut() {
            frame.set_resizable(resizable);
        }

        true
    }

    /// Whether the window is focused by any seat.
    #[inline]
    pub fn has_focus(&self) -> bool {
        !self.seat_focus.is_empty()
    }

    /// Whether the IME is allowed.
    #[inline]
    pub fn ime_allowed(&self) -> Option<ImeCapabilities> {
        self.text_input_state.as_ref().map(|state| state.capabilities())
    }

    pub(crate) fn text_input_state(&self) -> Option<&TextInputClientState> {
        self.text_input_state.as_ref()
    }

    /// Get the size of the window.
    #[inline]
    pub fn surface_size(&self) -> LogicalSize<u32> {
        self.size
    }

    /// Whether the window received initial configure event from the compositor.
    #[inline]
    pub fn is_configured(&self) -> bool {
        self.last_configure.is_some()
    }

    #[inline]
    pub fn is_decorated(&mut self) -> bool {
        let csd = self
            .last_configure
            .as_ref()
            .map(|configure| configure.decoration_mode == DecorationMode::Client)
            .unwrap_or(false);
        if let Some(frame) = csd.then_some(self.frame.as_ref()).flatten() {
            !frame.is_hidden()
        } else {
            // Server side decorations.
            true
        }
    }

    /// Get the outer size of the window.
    #[inline]
    pub fn outer_size(&self) -> LogicalSize<u32> {
        self.frame
            .as_ref()
            .map(|frame| frame.add_borders(self.size.width, self.size.height).into())
            .unwrap_or(self.size)
    }

    /// Register pointer on the top-level.
    pub fn pointer_entered(&mut self, added: Weak<ThemedPointer<WinitPointerData>>) {
        self.pointers.push(added);
        self.reload_cursor_style();

        let mode = self.cursor_grab_mode.user_grab_mode;
        let _ = self.set_cursor_grab_inner(mode);
    }

    /// Pointer has left the top-level.
    pub fn pointer_left(&mut self, removed: Weak<ThemedPointer<WinitPointerData>>) {
        let mut new_pointers = Vec::new();
        for pointer in self.pointers.drain(..) {
            if let Some(pointer) = pointer.upgrade() {
                if pointer.pointer() != removed.upgrade().unwrap().pointer() {
                    new_pointers.push(Arc::downgrade(&pointer));
                }
            }
        }

        self.pointers = new_pointers;
    }

    /// Refresh the decorations frame if it's present returning whether the client should redraw.
    pub fn refresh_frame(&mut self) -> bool {
        if let Some(frame) = self.frame.as_mut() {
            if !frame.is_hidden() && frame.is_dirty() {
                return frame.draw();
            }
        }

        false
    }

    /// Reload the cursor style on the given window.
    pub fn reload_cursor_style(&mut self) {
        if self.cursor_visible {
            match &self.selected_cursor {
                SelectedCursor::Named(icon) => self.set_cursor(*icon),
                SelectedCursor::Custom(cursor) => self.apply_custom_cursor(cursor),
            }
        } else {
            self.set_cursor_visible(self.cursor_visible);
        }
    }

    /// Reissue the transparency hint to the compositor.
    pub fn reload_transparency_hint(&self) {
        let surface = self.window.wl_surface();

        if self.transparent {
            surface.set_opaque_region(None);
        } else if let Ok(region) = Region::new(&*self.compositor) {
            region.add(0, 0, i32::MAX, i32::MAX);
            surface.set_opaque_region(Some(region.wl_region()));
        } else {
            warn!("Failed to mark window opaque.");
        }
    }

    /// A window that is neither maximized nor fullscreen takes a size request
    /// unless the compositor's layout sizes it (see [`Sizing`]). Tiled states
    /// alone do not refuse it: a compositor may mark a floating window tiled
    /// on every edge (cosmic-comp does so to clip its corners), and such a
    /// window is still sized by the client.
    #[inline]
    fn takes_size_requests(&self) -> bool {
        self.last_configure
            .as_ref()
            .is_none_or(|c| !(c.is_maximized() || c.is_fullscreen()))
            && !self.sizing.laid_out
    }

    /// Try to resize the window when the user can do so.
    pub fn request_surface_size(&mut self, surface_size: Size) -> PhysicalSize<u32> {
        if self.takes_size_requests() {
            let size = surface_size.to_logical(self.scale_factor());
            let size = self.sizing.requested(size);
            self.resize(size)
        }

        logical_to_physical_rounded(self.surface_size(), self.scale_factor())
    }

    /// Resize the window to the new surface size.
    fn resize(&mut self, surface_size: LogicalSize<u32>) {
        self.size = surface_size;

        // Update the stateless size.
        if Some(true) == self.last_configure.as_ref().map(Self::is_stateless) {
            self.stateless_size = surface_size;
        }

        // Update the inner frame.
        let ((x, y), outer_size) = if let Some(frame) = self.frame.as_mut() {
            // Resize only visible frame.
            if !frame.is_hidden() {
                frame.resize(
                    NonZeroU32::new(self.size.width).unwrap(),
                    NonZeroU32::new(self.size.height).unwrap(),
                );
            }

            (frame.location(), frame.add_borders(self.size.width, self.size.height).into())
        } else {
            ((0, 0), self.size)
        };

        // Reload the hint.
        self.reload_transparency_hint();

        // Set the window geometry.
        self.window.xdg_surface().set_window_geometry(
            x,
            y,
            outer_size.width as i32,
            outer_size.height as i32,
        );

        // Update the target viewport, this is used if and only if fractional scaling is in use.
        if let Some(viewport) = self.viewport.as_ref() {
            // Set surface size without the borders.
            viewport.set_destination(self.size.width as _, self.size.height as _);
        }

        // Update blur region with new size.
        if self.blur.is_some() {
            // NOTE: either user resized or configure, in both cases
            // the redraw scheduling is done on the caller side.
            let _ = self.set_blur(true);
        }
    }

    /// Get the scale factor of the window.
    #[inline]
    pub fn scale_factor(&self) -> f64 {
        self.scale_factor
    }

    /// Set the cursor icon.
    pub fn set_cursor(&mut self, cursor_icon: CursorIcon) {
        self.selected_cursor = SelectedCursor::Named(cursor_icon);

        if !self.cursor_visible {
            return;
        }

        self.apply_on_pointer(|pointer, _| {
            if pointer.set_cursor(&self.handle.connection, cursor_icon).is_err() {
                warn!("Failed to set cursor to {:?}", cursor_icon);
            }
        })
    }

    /// Set the custom cursor icon.
    pub(crate) fn set_custom_cursor(&mut self, cursor: CoreCustomCursor) {
        let cursor = match cursor.cast_ref::<WaylandCustomCursor>() {
            Some(cursor) => cursor,
            None => {
                tracing::error!("unrecognized cursor passed to Wayland backend");
                return;
            },
        };

        let cursor = {
            let mut pool = self.image_pool.lock().unwrap();
            CustomCursor::new(&mut pool, cursor)
        };

        if self.cursor_visible {
            self.apply_custom_cursor(&cursor);
        }

        self.selected_cursor = SelectedCursor::Custom(cursor);
    }

    fn apply_custom_cursor(&self, cursor: &CustomCursor) {
        self.apply_on_pointer(|pointer, data| {
            let surface = pointer.surface();

            let scale = if let Some(viewport) = data.viewport() {
                let scale = self.scale_factor();
                let size = PhysicalSize::new(cursor.w, cursor.h).to_logical(scale);
                viewport.set_destination(size.width, size.height);
                scale
            } else {
                let scale = surface.data::<SurfaceData>().unwrap().surface_data().scale_factor();
                surface.set_buffer_scale(scale);
                scale as f64
            };

            surface.attach(Some(cursor.buffer.wl_buffer()), 0, 0);
            if surface.version() >= 4 {
                surface.damage_buffer(0, 0, cursor.w, cursor.h);
            } else {
                let size = PhysicalSize::new(cursor.w, cursor.h).to_logical(scale);
                surface.damage(0, 0, size.width, size.height);
            }
            surface.commit();

            let serial = pointer
                .pointer()
                .data::<WinitPointerData>()
                .and_then(|data| data.pointer_data().latest_enter_serial())
                .unwrap();

            let hotspot =
                PhysicalPosition::new(cursor.hotspot_x, cursor.hotspot_y).to_logical(scale);
            pointer.pointer().set_cursor(serial, Some(surface), hotspot.x, hotspot.y);
        });
    }

    /// Set maximum inner window size.
    pub fn set_min_surface_size(&mut self, size: Option<LogicalSize<u32>>) {
        // Ensure that the window has the right minimum size.
        let mut size = size.unwrap_or(MIN_WINDOW_SIZE);
        size.width = size.width.max(MIN_WINDOW_SIZE.width);
        size.height = size.height.max(MIN_WINDOW_SIZE.height);

        // Add the borders.
        let size = self
            .frame
            .as_ref()
            .map(|frame| frame.add_borders(size.width, size.height).into())
            .unwrap_or(size);

        self.min_surface_size = size;
        self.window.set_min_size(Some(size.into()));
    }

    /// Set maximum inner window size.
    pub fn set_max_surface_size(&mut self, size: Option<LogicalSize<u32>>) {
        let size = size.map(|size| {
            self.frame
                .as_ref()
                .map(|frame| frame.add_borders(size.width, size.height).into())
                .unwrap_or(size)
        });

        self.max_surface_size = size;
        self.window.set_max_size(size.map(Into::into));
    }

    /// Set the CSD theme.
    pub fn set_theme(&mut self, theme: Option<Theme>) {
        self.theme = theme;
        #[cfg(feature = "sctk-adwaita")]
        if let Some(frame) = self.frame.as_mut() {
            frame.set_config(create_sctk_adwaita_config(theme))
        }
    }

    /// The current theme for CSD decorations.
    #[inline]
    pub fn theme(&self) -> Option<Theme> {
        self.theme
    }

    /// Set the cursor grabbing state on the top-level.
    pub fn set_cursor_grab(&mut self, mode: CursorGrabMode) -> Result<(), RequestError> {
        if self.cursor_grab_mode.user_grab_mode == mode {
            return Ok(());
        }

        self.set_cursor_grab_inner(mode)?;
        // Update user grab on success.
        self.cursor_grab_mode.user_grab_mode = mode;
        Ok(())
    }

    /// Reload the hints for minimum and maximum sizes.
    pub fn reload_min_max_hints(&mut self) {
        self.set_min_surface_size(Some(self.min_surface_size));
        self.set_max_surface_size(self.max_surface_size);
    }

    /// Set the grabbing state on the surface.
    fn set_cursor_grab_inner(&mut self, mode: CursorGrabMode) -> Result<(), RequestError> {
        let pointer_constraints = match self.pointer_constraints.as_ref() {
            Some(pointer_constraints) => pointer_constraints,
            None if mode == CursorGrabMode::None => return Ok(()),
            None => {
                return Err(
                    NotSupportedError::new("zwp_pointer_constraints is not available").into()
                );
            },
        };

        let mut unset_old = false;
        match self.cursor_grab_mode.current_grab_mode {
            CursorGrabMode::None => unset_old = true,
            CursorGrabMode::Confined => self.apply_on_pointer(|_, data| {
                data.unconfine_pointer();
                unset_old = true;
            }),
            CursorGrabMode::Locked => {
                self.apply_on_pointer(|_, data| {
                    data.unlock_pointer();
                    unset_old = true;
                });
            },
        }

        // In case we haven't unset the old mode, it means that we don't have a cursor above
        // the window, thus just wait for it to re-appear.
        if !unset_old {
            return Ok(());
        }

        let mut set_mode = false;
        let surface = self.window.wl_surface();
        match mode {
            CursorGrabMode::Locked => self.apply_on_pointer(|pointer, data| {
                let pointer = pointer.pointer();
                data.lock_pointer(pointer_constraints, surface, pointer, &self.queue_handle);
                set_mode = true;
            }),
            CursorGrabMode::Confined => self.apply_on_pointer(|pointer, data| {
                let pointer = pointer.pointer();
                data.confine_pointer(pointer_constraints, surface, pointer, &self.queue_handle);
                set_mode = true;
            }),
            CursorGrabMode::None => {
                // Current lock/confine was already removed.
                set_mode = true;
            },
        }

        // Replace the current grab mode after we've ensure that it got updated.
        if set_mode {
            self.cursor_grab_mode.current_grab_mode = mode;
        }

        Ok(())
    }

    pub fn show_window_menu(&self, position: LogicalPosition<u32>) {
        // TODO(kchibisov) handle touch serials.
        self.apply_on_pointer(|_, data| {
            let serial = data.latest_button_serial();
            let seat = data.seat();
            self.window.show_window_menu(seat, serial, position.into());
        });
    }

    /// Set the position of the cursor.
    pub fn set_cursor_position(&self, position: LogicalPosition<f64>) -> Result<(), RequestError> {
        if self.pointer_constraints.is_none() {
            return Err(NotSupportedError::new("zwp_pointer_constraints is not available").into());
        }

        // Position can be set only for locked cursor.
        if self.cursor_grab_mode.current_grab_mode != CursorGrabMode::Locked {
            return Err(NotSupportedError::new(
                "cursor position could only be changed for locked pointer",
            )
            .into());
        }

        self.apply_on_pointer(|_, data| {
            data.set_locked_cursor_position(position.x, position.y);
        });

        Ok(())
    }

    /// Set the visibility state of the cursor.
    pub fn set_cursor_visible(&mut self, cursor_visible: bool) {
        self.cursor_visible = cursor_visible;

        if self.cursor_visible {
            match &self.selected_cursor {
                SelectedCursor::Named(icon) => self.set_cursor(*icon),
                SelectedCursor::Custom(cursor) => self.apply_custom_cursor(cursor),
            }
        } else {
            for pointer in self.pointers.iter().filter_map(|pointer| pointer.upgrade()) {
                let latest_enter_serial = pointer.pointer().winit_data().latest_enter_serial();

                pointer.pointer().set_cursor(latest_enter_serial, None, 0, 0);
            }
        }
    }

    /// Whether show or hide client side decorations.
    #[inline]
    pub fn set_decorate(&mut self, decorate: bool) {
        if decorate == self.decorate && !self.prefer_csd {
            return;
        }

        self.decorate = decorate;

        match self.last_configure.as_ref().map(|configure| configure.decoration_mode) {
            Some(DecorationMode::Server) if !self.decorate => {
                // To disable decorations we should request client and hide the frame.
                self.window.request_decoration_mode(Some(DecorationMode::Client))
            },
            _ if self.decorate && self.prefer_csd => {
                self.window.request_decoration_mode(Some(DecorationMode::Client))
            },
            _ if self.decorate => self.window.request_decoration_mode(Some(DecorationMode::Server)),
            _ => (),
        }

        if let Some(frame) = self.frame.as_mut() {
            frame.set_hidden(!decorate);
            // Force the resize.
            self.resize(self.size);
        }
    }

    /// Add seat focus for the window.
    #[inline]
    pub fn add_seat_focus(&mut self, seat: ObjectId) {
        self.seat_focus.insert(seat);
    }

    /// Remove seat focus from the window.
    #[inline]
    pub fn remove_seat_focus(&mut self, seat: &ObjectId) {
        self.seat_focus.remove(seat);
    }

    /// Atomically update input method state.
    ///
    /// Returns `None` if an input method state haven't changed. Alternatively `Some(true)` and
    /// `Some(false)` is returned respectfully.
    pub fn request_ime_update(
        &mut self,
        request: ImeRequest,
    ) -> Result<Option<bool>, ImeRequestError> {
        let state_change = match request {
            ImeRequest::Enable(enable) => {
                let (capabilities, request_data) = enable.into_raw();

                if self.text_input_state.is_some() {
                    return Err(ImeRequestError::AlreadyEnabled);
                }

                self.text_input_state = Some(TextInputClientState::new(
                    capabilities,
                    request_data,
                    self.scale_factor(),
                ));
                true
            },
            ImeRequest::Update(request_data) => {
                let scale_factor = self.scale_factor();
                if let Some(text_input_state) = self.text_input_state.as_mut() {
                    text_input_state.update(request_data, scale_factor);
                } else {
                    return Err(ImeRequestError::NotEnabled);
                }
                false
            },
            ImeRequest::Disable => {
                self.text_input_state = None;
                true
            },
        };

        // Only one input method may be active per (seat, surface),
        // but there may be multiple seats focused on a surface,
        // resulting in multiple text input objects.
        //
        // WARNING: this doesn't actually handle different seats with independent cursors. There's
        // no API to set a per-seat input method state, so they all share a single state.
        for text_input in &self.text_inputs {
            text_input.set_state(self.text_input_state.as_ref(), state_change);
        }

        if state_change { Ok(Some(self.text_input_state.is_some())) } else { Ok(None) }
    }

    /// Set the scale factor for the given window.
    #[inline]
    pub fn set_scale_factor(&mut self, scale_factor: f64) {
        self.scale_factor = scale_factor;

        // NOTE: When fractional scaling is not used update the buffer scale.
        if self.fractional_scale.is_none() {
            let _ = self.window.set_buffer_scale(self.scale_factor as _);
        }

        if let Some(frame) = self.frame.as_mut() {
            frame.set_scaling_factor(scale_factor);
        }
    }

    /// Make window background blurred.
    ///
    /// Returns `true` if redraw is required.
    #[must_use]
    pub fn set_blur(&mut self, blurred: bool) -> bool {
        if !blurred {
            self.blur = None;
            return true;
        }

        let mgr = match self.blur_manager.as_mut() {
            Some(mgr) => mgr,
            None => {
                info!("Blur manager unavailable, unable to change blur");
                return false;
            },
        };

        let blur = match self.blur.as_ref() {
            Some(blur) => blur,
            None => {
                self.blur = Some(mgr.new_blur_effect(self.window.wl_surface(), &self.queue_handle));
                self.blur.as_ref().unwrap()
            },
        };

        if let Ok(region) = Region::new(&*self.compositor) {
            region.add(0, 0, i32::MAX, i32::MAX);
            blur.set_blur(Some(&region))
        } else {
            false
        }
    }

    /// Set the window title to a new value.
    ///
    /// This will automatically truncate the title to something meaningful.
    pub fn set_title(&mut self, mut title: String) {
        // Truncate the title to at most 1024 bytes, so that it does not blow up the protocol
        // messages
        if title.len() > 1024 {
            let mut new_len = 1024;
            while !title.is_char_boundary(new_len) {
                new_len -= 1;
            }
            title.truncate(new_len);
        }

        // Update the CSD title.
        if let Some(frame) = self.frame.as_mut() {
            frame.set_title(&title);
        }

        self.window.set_title(&title);
        self.title = title;
    }

    /// Set the window's icon
    pub fn set_window_icon(&mut self, window_icon: Option<winit_core::icon::Icon>) {
        let xdg_toplevel_icon_manager = match self.xdg_toplevel_icon_manager.as_ref() {
            Some(xdg_toplevel_icon_manager) => xdg_toplevel_icon_manager,
            None => {
                warn!("`xdg_toplevel_icon_manager_v1` is not supported");
                return;
            },
        };

        let (toplevel_icon, xdg_toplevel_icon) = match window_icon {
            Some(icon) => {
                let mut image_pool = self.image_pool.lock().unwrap();
                let toplevel_icon = match ToplevelIcon::new(icon, &mut image_pool) {
                    Ok(toplevel_icon) => toplevel_icon,
                    Err(error) => {
                        warn!("Error setting window icon: {error}");
                        return;
                    },
                };

                let xdg_toplevel_icon =
                    xdg_toplevel_icon_manager.create_icon(&self.queue_handle, GlobalData);

                toplevel_icon.add_buffer(&xdg_toplevel_icon);

                (Some(toplevel_icon), Some(xdg_toplevel_icon))
            },
            None => (None, None),
        };

        xdg_toplevel_icon_manager.set_icon(self.window.xdg_toplevel(), xdg_toplevel_icon.as_ref());
        self.toplevel_icon = toplevel_icon;

        if let Some(xdg_toplevel_icon) = xdg_toplevel_icon {
            xdg_toplevel_icon.destroy();
        }
    }

    /// Mark the window as transparent.
    #[inline]
    pub fn set_transparent(&mut self, transparent: bool) {
        self.transparent = transparent;
        self.reload_transparency_hint();
    }

    /// Register text input on the top-level.
    #[inline]
    pub fn text_input_entered(&mut self, text_input: &ZwpTextInputV3) {
        if !self.text_inputs.iter().any(|t| t == text_input) {
            self.text_inputs.push(text_input.clone());
        }
    }

    /// The text input left the top-level.
    #[inline]
    pub fn text_input_left(&mut self, text_input: &ZwpTextInputV3) {
        if let Some(position) = self.text_inputs.iter().position(|t| t == text_input) {
            self.text_inputs.remove(position);
        }
    }

    /// Get the cached title.
    #[inline]
    pub fn title(&self) -> &str {
        &self.title
    }
}

impl Drop for WindowState {
    fn drop(&mut self) {
        if let Some(fs) = self.fractional_scale.take() {
            fs.destroy();
        }

        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }

        // NOTE: the wl_surface used by the window is being cleaned up when
        // dropping SCTK `Window`.
    }
}

/// The state of the cursor grabs.
#[derive(Clone, Copy, Debug)]
struct GrabState {
    /// The grab mode requested by the user.
    user_grab_mode: CursorGrabMode,

    /// The current grab mode.
    current_grab_mode: CursorGrabMode,
}

impl GrabState {
    fn new() -> Self {
        Self { user_grab_mode: CursorGrabMode::None, current_grab_mode: CursorGrabMode::None }
    }
}

/// The state of the frame callback.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameCallbackState {
    /// No frame callback was requested.
    #[default]
    None,
    /// The frame callback was requested, but not yet arrived, the redraw events are throttled.
    Requested,
    /// The callback was marked as done, and user could receive redraw requested
    Received,
}

fn resize_direction_to_xdg(direction: ResizeDirection) -> XdgResizeEdge {
    match direction {
        ResizeDirection::North => XdgResizeEdge::Top,
        ResizeDirection::West => XdgResizeEdge::Left,
        ResizeDirection::NorthWest => XdgResizeEdge::TopLeft,
        ResizeDirection::NorthEast => XdgResizeEdge::TopRight,
        ResizeDirection::East => XdgResizeEdge::Right,
        ResizeDirection::SouthWest => XdgResizeEdge::BottomLeft,
        ResizeDirection::SouthEast => XdgResizeEdge::BottomRight,
        ResizeDirection::South => XdgResizeEdge::Bottom,
    }
}

#[cfg(feature = "sctk-adwaita")]
fn create_sctk_adwaita_config(theme: Option<Theme>) -> sctk_adwaita::FrameConfig {
    let config = match theme {
        Some(Theme::Light) => sctk_adwaita::FrameConfig::light(),
        Some(Theme::Dark) => sctk_adwaita::FrameConfig::dark(),
        None => sctk_adwaita::FrameConfig::auto(),
    };
    #[cfg(feature = "csd-adwaita-notitlebar")]
    let config = config.hide_titlebar(true);
    config
}

/// Who sizes a window: the client and the user, or the compositor's layout.
///
/// The xdg states cannot tell: cosmic-comp marks a floating window tiled on
/// every edge, as it does a real tile. Nor does a floating window's
/// configured size follow the client: cosmic-comp sets it only when it
/// places the window (map, snap, maximize, an output change, a drag), so
/// focus and activation configures repeat whatever it set last, often the
/// opening size. So the rule reads changes, not values:
///
/// - A configure that repeats the compositor's previous size says nothing
///   new about the size: a floating window keeps the size it chose. Nor
///   does one at a size the client chose and has since replaced, sent
///   before the compositor saw the newer request.
/// - The first configure after the client picked its size may trim it to
///   fit where the compositor placed it (see [`trims`]): the window takes
///   the trimmed size as its own.
/// - Any other configure with a new size that is not the one the client
///   chose is the layout placing the window (a tile, a snap, maximize): the
///   window is laid out and takes no size request.
/// - A configure back at a size the window had while floating hands the
///   size back: the size it chose (unsnap, unmaximize), or the compositor's
///   size from before the layout (floating again: cosmic-comp restores the
///   last size it configured, often the opening size).
/// - Every configure of a drag (Resizing), and the next one, which ends
///   it, is the user's choice: cosmic-comp sets Resizing only on floating
///   windows. A maximized or fullscreen configure never is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Sizing {
    /// The size the client or the user last chose.
    chosen: Option<LogicalSize<u32>>,
    /// Sizes the client chose before `chosen`, newest last.
    replaced: Vec<LogicalSize<u32>>,
    /// The size the compositor last configured.
    configured: Option<LogicalSize<u32>>,
    /// The compositor's size when its layout took the window.
    before_layout: Option<LogicalSize<u32>>,
    /// The largest size the compositor suggests, from the last configure.
    bounds: Option<LogicalSize<u32>>,
    /// The last configure was part of a drag.
    dragging: bool,
    /// The compositor's layout sizes the window.
    laid_out: bool,
}

/// What a configure says about the size.
#[derive(Clone, Copy, Debug, Default)]
struct Configure {
    /// The size it sets; `None` lets the client pick.
    size: Option<LogicalSize<u32>>,
    /// The user is dragging an edge.
    resizing: bool,
    /// Maximized or fullscreen.
    held: bool,
    /// The largest size the client should take (configure_bounds).
    bounds: Option<LogicalSize<u32>>,
}

/// Replaced sizes kept for telling a stale configure: a configure lags the
/// request it answers by a frame or two, never by this many files.
const MAX_REPLACED: usize = 8;

impl Sizing {
    /// The client asks for `size`; returns the size it takes, kept within
    /// the compositor's bounds.
    fn requested(&mut self, size: LogicalSize<u32>) -> LogicalSize<u32> {
        let size = match self.bounds {
            Some(b) => LogicalSize::new(size.width.min(b.width), size.height.min(b.height)),
            None => size,
        };
        if let Some(old) = self.chosen.replace(size) {
            if self.replaced.len() == MAX_REPLACED {
                self.replaced.remove(0);
            }
            self.replaced.push(old);
        }
        size
    }

    /// Whether configure `c` carries a size the user is dragging the window
    /// to, rather than a maximize, full screen or layout.
    fn by_user(&self, c: &Configure) -> bool {
        c.size.is_some() && !c.held && (c.resizing || self.dragging)
    }

    /// After a configure, in which the client picked `picked` if the
    /// configure let it. Also returns whether the window keeps its own size
    /// rather than take the configured one.
    fn configured(self, c: Configure, picked: LogicalSize<u32>) -> (Self, bool) {
        let Some(size) = c.size else {
            let next = Self {
                chosen: Some(picked),
                bounds: c.bounds,
                ..Self::default()
            };
            return (next, false);
        };
        let user = self.by_user(&c);
        let placing = self.configured.is_none() && !self.laid_out;
        // A size the client chose before its latest request, or one the
        // compositor trimmed from it as it mapped the window.
        let stale = self.replaced.contains(&size)
            || (placing && self.replaced.iter().any(|&old| trims(old, size, c.bounds)));
        let trimmed = placing
            && !stale
            && self
                .chosen
                .is_some_and(|chosen| trims(chosen, size, c.bounds));
        let floating_size =
            self.chosen == Some(size) || (self.laid_out && self.before_layout == Some(size));
        let repeat = self.configured == Some(size) || stale;
        let laid_out = self.laid_out;
        let before = self.configured;
        let next = Self {
            configured: Some(size),
            bounds: c.bounds,
            dragging: c.resizing,
            ..self
        };
        if user || trimmed || floating_size {
            let next = Self {
                chosen: Some(size),
                laid_out: false,
                before_layout: None,
                ..next
            };
            return (next, false);
        }
        if laid_out {
            return (next, false);
        }
        if repeat {
            return (next, true);
        }
        (
            Self {
                laid_out: true,
                before_layout: before,
                ..next
            },
            false,
        )
    }
}

/// Whether `got` is `chosen` trimmed to fit where the compositor placed a
/// new window. cosmic-comp keeps a window inside the free area, cutting
/// either axis to the bound, and cuts the height, never the width, of one
/// it cascades below the window opened before it. So: no larger on either
/// axis, a shorter width only at the bound, and a shorter height at the
/// bound or with the width kept. A tile shorter on both axes at no bound,
/// or narrower at no bound, is the layout's; one exactly as wide as the
/// window and shorter cannot be told from a cascade.
fn trims(
    chosen: LogicalSize<u32>,
    got: LogicalSize<u32>,
    bounds: Option<LogicalSize<u32>>,
) -> bool {
    let at_bound = |len: u32, bound: Option<u32>| bound == Some(len);
    let (bw, bh) = (bounds.map(|b| b.width), bounds.map(|b| b.height));
    let width = got.width == chosen.width || (got.width < chosen.width && at_bound(got.width, bw));
    let height = got.height == chosen.height
        || (got.height < chosen.height && (at_bound(got.height, bh) || got.width == chosen.width));
    width && height
}

#[cfg(test)]
mod sizing_tests {
    //! Configure sequences as cosmic-comp (cf6fb13) sends them: the size in
    //! a configure is the toplevel's pending size, set only by
    //! `CosmicSurface::set_geometry` (map, snap, maximize, output change,
    //! the resize grab), so focus and activation configures repeat it.
    use super::*;

    fn sz(w: u32, h: u32) -> LogicalSize<u32> {
        LogicalSize::new(w, h)
    }

    /// A window as a client sees it: what winit's `configure` and
    /// `request_surface_size` do to its size.
    struct Window {
        sizing: Sizing,
        size: LogicalSize<u32>,
        maximized: bool,
        /// The configure_bounds cosmic-comp sends from the map on.
        bounds: Option<LogicalSize<u32>>,
    }

    impl Window {
        /// Mapped floating: the initial configure (0, 0) lets the client
        /// pick, and the map configures its geometry at that size, twice
        /// (the states change between them).
        fn mapped(at: LogicalSize<u32>) -> Self {
            let mut w = Window {
                sizing: Sizing::default(),
                size: at,
                maximized: false,
                bounds: Some(SCREEN),
            };
            w.pick();
            w.configure(at);
            w.configure(at);
            w
        }

        fn pick(&mut self) {
            let c = Configure::default();
            self.sizing = std::mem::take(&mut self.sizing).configured(c, self.size).0;
        }

        fn takes_requests(&self) -> bool {
            !self.maximized && !self.sizing.laid_out
        }

        /// The app asks for `size`; returns whether the window took it.
        fn request(&mut self, size: LogicalSize<u32>) -> bool {
            if self.takes_requests() {
                self.size = self.sizing.requested(size);
                true
            } else {
                false
            }
        }

        fn apply(&mut self, size: LogicalSize<u32>, resizing: bool) {
            let c = Configure {
                size: Some(size),
                resizing,
                held: self.maximized,
                bounds: self.bounds,
            };
            let (next, keep) = std::mem::take(&mut self.sizing).configured(c, size);
            self.sizing = next;
            if !keep {
                self.size = size;
            }
        }

        fn configure(&mut self, size: LogicalSize<u32>) {
            self.apply(size, false);
        }

        fn drag(&mut self, size: LogicalSize<u32>) {
            self.apply(size, true);
        }
    }

    const OPENED: LogicalSize<u32> = LogicalSize::new(640, 560);
    /// The screen's free area: a 1920x1080 screen less the panel and dock.
    const SCREEN: LogicalSize<u32> = LogicalSize::new(1920, 1000);

    /// A window before cosmic-comp maps it: it picked `at` at the initial
    /// configure, which carries no bounds.
    fn picked(at: LogicalSize<u32>) -> Window {
        let mut w = Window {
            sizing: Sizing::default(),
            size: at,
            maximized: false,
            bounds: None,
        };
        w.pick();
        w.bounds = Some(SCREEN);
        w
    }

    #[test]
    fn only_a_drag_and_the_configure_that_ends_it_are_the_users() {
        let mut w = Window::mapped(OPENED);
        let c = |size, resizing, held| Configure { size, resizing, held, bounds: Some(SCREEN) };
        let by_user = |w: &Window, size, resizing, held| w.sizing.by_user(&c(size, resizing, held));
        assert!(!by_user(&w, Some(sz(800, 600)), false, false), "a tile or snap");
        assert!(by_user(&w, Some(sz(800, 600)), true, false), "a drag");
        assert!(!by_user(&w, Some(sz(800, 600)), true, true), "maximized");
        assert!(!by_user(&w, None, true, false), "the client picks");
        w.drag(sz(800, 600));
        assert!(by_user(&w, Some(sz(810, 600)), false, false), "the drag's last configure");
        w.configure(sz(810, 600));
        assert!(!by_user(&w, Some(sz(900, 600)), false, false), "after the drag");
    }

    #[test]
    fn focus_changes_after_any_number_of_app_resizes_keep_the_apps_size() {
        for resizes in 1..=3 {
            let mut w = Window::mapped(OPENED);
            for i in 0..resizes {
                let file = sz(800 + 100 * i, 500 + 50 * i);
                assert!(w.request(file), "request {i} after {resizes}");
                // Focus and activation: the size cosmic placed it at.
                w.configure(OPENED);
                w.configure(OPENED);
                assert_eq!(w.size, file, "after {resizes} resizes");
                assert!(w.takes_requests(), "after {resizes} resizes");
            }
        }
    }

    #[test]
    fn requests_before_the_map_configure_keep_the_last_size() {
        for requests in 1..=3 {
            // The initial configure lets the client pick; the map
            // configure, at the size it committed, comes after the app
            // already asked for the file's size.
            let mut w = picked(OPENED);
            let mut last = OPENED;
            for i in 0..requests {
                // The first as tall as the window opened, wider only.
                last = sz(900 + 10 * i, 560 + 40 * i);
                assert!(w.request(last));
            }
            w.configure(OPENED);
            w.configure(OPENED);
            assert_eq!(w.size, last, "{requests} requests");
            assert!(w.takes_requests(), "{requests} requests");
        }
    }

    #[test]
    fn two_requests_in_flight_then_an_older_configure_keep_the_last_size() {
        let mut w = Window::mapped(OPENED);
        w.request(sz(1000, 339));
        w.request(sz(960, 679));
        w.configure(OPENED);
        assert_eq!(w.size, sz(960, 679));
        assert!(w.takes_requests());
    }

    #[test]
    fn a_drag_released_on_a_size_the_client_never_saw_is_the_users() {
        let mut w = Window::mapped(OPENED);
        w.request(sz(1000, 339));
        // cosmic sends a drag configure only once the last one is
        // committed; the release carries the latest pointer size.
        w.drag(sz(1020, 360));
        w.configure(sz(1100, 420));
        assert_eq!(w.size, sz(1100, 420));
        assert!(w.takes_requests());
        // Focus repeats the released size; the next file resizes.
        assert!(w.request(sz(360, 972)));
        w.configure(sz(1100, 420));
        assert_eq!(w.size, sz(360, 972));
    }

    #[test]
    fn a_slow_renderer_during_a_drag_still_leaves_the_size_the_users() {
        let mut w = Window::mapped(OPENED);
        // One drag configure, then nothing until the release (the client
        // was still drawing), which jumps far.
        w.drag(sz(660, 580));
        w.configure(sz(1400, 900));
        assert_eq!(w.size, sz(1400, 900));
        assert!(w.takes_requests());
        // A second drag works as well.
        w.drag(sz(1300, 900));
        w.configure(sz(1200, 800));
        assert!(w.takes_requests());
    }

    #[test]
    fn snapped_is_laid_out_and_unsnapped_takes_requests_again() {
        let mut w = Window::mapped(OPENED);
        w.request(sz(1000, 339));
        // super+arrow: the snapped half.
        w.configure(sz(958, 1040));
        assert_eq!(w.size, sz(958, 1040));
        assert!(!w.takes_requests());
        // Focus changes repeat the half.
        w.configure(sz(958, 1040));
        assert!(!w.request(sz(360, 972)));
        assert_eq!(w.size, sz(958, 1040));
        // Unsnapped: back at the size it had (`last_geometry`).
        w.configure(sz(1000, 339));
        assert!(w.takes_requests());
        assert!(w.request(sz(360, 972)));
    }

    #[test]
    fn maximized_then_restored_takes_requests_again() {
        let mut w = Window::mapped(OPENED);
        w.request(sz(1000, 339));
        w.maximized = true;
        w.configure(sz(1920, 1040));
        assert!(!w.request(sz(360, 972)));
        w.maximized = false;
        w.configure(sz(1000, 339));
        assert!(w.takes_requests());
        assert!(w.request(sz(360, 972)));
    }

    #[test]
    fn a_window_in_an_autotiled_workspace_keeps_its_tile() {
        // The initial configure lets the client pick; the app sizes the
        // file before the tile configure arrives.
        let mut w = picked(OPENED);
        assert!(w.request(sz(1000, 347)));
        w.configure(sz(1264, 784));
        w.configure(sz(1264, 784));
        assert_eq!(w.size, sz(1264, 784));
        assert!(!w.request(sz(360, 972)));
        // Another window joins: the tile shrinks, and stays the layout's.
        w.configure(sz(628, 784));
        assert_eq!(w.size, sz(628, 784));
        assert!(!w.request(sz(360, 972)));
    }

    #[test]
    fn an_output_change_at_the_windows_size_changes_nothing() {
        let mut w = Window::mapped(OPENED);
        w.request(sz(1000, 339));
        // floating/mod.rs: an output or scale change sets the geometry the
        // window has.
        w.configure(sz(1000, 339));
        assert!(w.takes_requests());
        w.configure(sz(1000, 339));
        assert!(w.request(sz(360, 972)));
    }

    #[test]
    fn an_output_change_that_shrinks_the_window_is_the_compositors() {
        let mut w = Window::mapped(OPENED);
        w.request(sz(1600, 900));
        // Moved to a smaller output, constrained to fit it.
        w.configure(sz(1200, 700));
        assert_eq!(w.size, sz(1200, 700));
        assert!(!w.takes_requests());
        // The user's drag hands it back.
        w.drag(sz(1180, 700));
        w.configure(sz(1180, 700));
        assert!(w.takes_requests());
    }

    #[test]
    fn a_new_window_trimmed_to_the_free_area_takes_requests() {
        // floating/mod.rs: the map keeps a new window inside the output's
        // non-exclusive zone, the bounds it sends with the map configure.
        for (opened, mapped) in [
            (sz(864, 1080), sz(864, 1000)),
            (sz(2000, 600), sz(1920, 600)),
            (sz(2000, 1080), sz(1920, 1000)),
        ] {
            let mut w = picked(opened);
            w.configure(mapped);
            w.configure(mapped);
            assert_eq!(w.size, mapped);
            assert!(w.takes_requests(), "{opened:?}");
            assert!(w.request(sz(1000, 339)));
            w.configure(mapped);
            assert_eq!(w.size, sz(1000, 339));
        }
    }

    #[test]
    fn a_new_window_cut_to_fit_below_the_last_one_opened_takes_requests() {
        // floating/mod.rs: a new window cascades below the last one opened
        // (a Files window not moved since), its height cut to end 16 above
        // the free area's bottom.
        let mut w = picked(sz(700, 900));
        w.configure(sz(700, 636));
        w.configure(sz(700, 636));
        assert_eq!(w.size, sz(700, 636));
        assert!(w.takes_requests());
        assert!(w.request(sz(360, 180)));
        w.configure(sz(700, 636));
        assert_eq!(w.size, sz(360, 180));
    }

    #[test]
    fn a_request_before_a_trimmed_map_keeps_the_requested_size() {
        // cosmic-comp trims the size it saw committed, the opening one,
        // while the client has already asked for the file's size.
        for (opened, request, mapped) in [
            // Cascaded below the last window opened: height cut.
            (sz(640, 560), sz(1000, 347), sz(640, 500)),
            // Kept inside the free area: height cut to the bound.
            (sz(720, 800), sz(900, 400), sz(720, 712)),
        ] {
            let mut w = picked(opened);
            w.bounds = Some(sz(1280, 712));
            assert!(w.request(request));
            w.configure(mapped);
            w.configure(mapped);
            assert_eq!(w.size, request, "{opened:?} mapped {mapped:?}");
            assert!(w.takes_requests(), "{opened:?} mapped {mapped:?}");
            assert!(w.request(sz(360, 180)));
            w.configure(mapped);
            assert_eq!(w.size, sz(360, 180));
        }
    }

    #[test]
    fn a_new_window_given_a_narrower_tile_keeps_the_tile() {
        // Autotile split side by side: the tile is as tall as the window
        // happened to open, and narrower at no bound.
        let mut w = picked(sz(944, 700));
        w.configure(sz(628, 700));
        assert_eq!(w.size, sz(628, 700));
        assert!(!w.takes_requests());
    }

    #[test]
    fn a_new_window_given_a_smaller_tile_keeps_the_tile() {
        // Autotile with three windows: a quarter, smaller than the window
        // on both axes but at no bound.
        let mut w = picked(sz(1700, 900));
        w.configure(sz(952, 492));
        assert_eq!(w.size, sz(952, 492));
        assert!(!w.takes_requests());
    }

    #[test]
    fn a_request_past_the_free_area_is_trimmed_to_it() {
        let mut w = Window::mapped(OPENED);
        assert!(w.request(sz(864, 1080)));
        assert_eq!(w.size, sz(864, 1000));
        // Focus repeats the map size; the trimmed size stays.
        w.configure(OPENED);
        assert_eq!(w.size, sz(864, 1000));
        assert!(w.takes_requests());
    }

    #[test]
    fn floating_again_after_a_tile_takes_requests() {
        // workspace toggle: floating unmap keeps cosmic's last configured
        // size (floating/mod.rs `unmap`), the floating map restores it.
        for requests in [1, 2, 12] {
            let mut w = Window::mapped(OPENED);
            for i in 0..requests {
                w.request(sz(700 + 10 * i, 500));
            }
            w.configure(sz(1264, 784));
            w.configure(sz(1264, 784));
            assert!(!w.takes_requests(), "{requests} requests");
            w.configure(OPENED);
            assert_eq!(w.size, OPENED);
            assert!(w.takes_requests(), "{requests} requests");
            assert!(w.request(sz(360, 972)));
        }
    }

    #[test]
    fn floating_again_after_a_tile_restores_the_users_size() {
        let mut w = Window::mapped(OPENED);
        w.drag(sz(900, 700));
        w.configure(sz(900, 700));
        w.request(sz(1000, 339));
        w.configure(sz(1264, 784));
        assert!(!w.takes_requests());
        w.configure(sz(900, 700));
        assert!(w.takes_requests());
    }

    #[test]
    fn a_keyboard_resize_then_maximize_and_restore_takes_requests() {
        let mut w = Window::mapped(OPENED);
        w.request(sz(1000, 339));
        // shell/mod.rs: a keyboard resize sends Resizing configures and
        // ends with no configure of its own.
        w.drag(sz(1040, 339));
        w.drag(sz(1080, 339));
        w.maximized = true;
        w.configure(sz(1920, 1000));
        w.maximized = false;
        // Restored to the size it had (`original_geometry`).
        w.configure(sz(1080, 339));
        assert!(w.takes_requests());
        assert!(w.request(sz(360, 972)));
    }
}
