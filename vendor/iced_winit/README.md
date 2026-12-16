# iced_winit (vendored patch)

Vendored from the pinned libcosmic revision `1f8d8786940cc6db59d412153c5a03f69a20375c`
(`iced/winit`, iced fork 0.14.0) and wired in via
`[patch."https://github.com/pop-os/libcosmic.git"]` in the root `Cargo.toml`.
Everything except `Cargo.toml`, the `window::Action::Resize` arm of
`run_action` in `src/lib.rs`, the `mod centre;` line there and
`src/centre.rs` is byte-identical to upstream. Upstream's README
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

## Keeping the window centred (X11)

On a backend where the client places its own window (X11; Wayland has no
window position), the `Resize` arm also moves the window so that it grows
and shrinks about its centre, kept on its monitor
(`centre::kept_centred`). The window's outer size is read before the
request: winit's X11 backend reports the requested size at once, before the
X server has applied it. A window manager that refuses moves (a tiling one)
leaves the window where it is.
