# iced_winit (vendored patch)

Vendored from the pinned libcosmic revision `1f8d8786940cc6db59d412153c5a03f69a20375c`
(`iced/winit`, iced fork 0.14.0) and wired in via
`[patch."https://github.com/pop-os/libcosmic.git"]` in the root `Cargo.toml`.
Everything except `Cargo.toml` (an `x11rb` dependency), the
`window::Action::Resize` arm of `run_action` in `src/lib.rs`, the
`center::opened` call after `create_window` and the `mod center;` line there,
`src/center.rs`, and one line of the layer-surface `Size` action in
`src/platform_specific/wayland/event_loop/state.rs` is byte-identical to
upstream. Upstream's README
is `UPSTREAM-README.md`.

`Cargo.toml` is the manifest `cargo vendor` writes for this crate (workspace
fields filled in), with the sibling path dependencies pointed back at the
libcosmic git repository and upstream's lints allowed, as Cargo does for any
git dependency.

## Why

The previewer sizes its window to each file with `window::resize`. On
Wayland, winit applies a size request at once and returns the new size from
`request_surface_size`, sending no `SurfaceResized` event for it (only X11,
which asks the X server, reports the size later as an event). `run_action`
dropped that return value, so on Wayland the window geometry changed while
iced kept laying out and drawing at the old size, and the program never
heard of the resize.

## The patch

When `request_surface_size` returns a size different from the backend's own
size just before the request, `run_action` sends
`WindowEvent::SurfaceResized(size)` into the event loop's own control
channel. The usual resize path then updates the viewport, rebuilds the
surface and the layout, and tells the program, exactly as for a
compositor-driven resize.

The comparison is with the backend's size, not iced's: iced's lags while an
earlier resize event is still queued, so two requests in a row (A, then back
to the size on screen) would otherwise leave iced drawing at A.

## Keeping the window centered (X11)

On a backend where the client places its own window (X11; Wayland has no
window position), a window opens centered on its monitor's work area, and the
`Resize` arm moves it so that each new size is centered there too, as macOS
Quick Look does (`src/center.rs`).

- The work area is the window manager's `_NET_WORKAREA` for the current
  desktop, cut to the window's monitor; without one, the whole monitor.
- Once the user moves the window (it is found more than a few pixels from
  where the program last put it), new sizes are centered on the user's spot
  instead.
- A size too large for the area is kept on it, without moving the center
  that later sizes return to.
- The window's outer size is read before the request: winit's X11 backend
  reports the requested size at once, before the X server has applied it.
- A window manager that refuses moves (a tiling one) leaves the window
  where it puts it.

## Layer-surface resize

Resizing a layer surface sends the program a configure at the new size at
once, before the compositor's. Upstream built its height from the requested
width, so every resize briefly made the surface square (the previewer's
overlay, `src/overlay.rs`, resizes this way for each file). The patch takes
the height from the requested height.
