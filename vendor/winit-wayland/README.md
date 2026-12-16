# winit-wayland (vendored patch)

Vendored from pop-os/winit tag `cosmic-0.14`
(`71ce08c043814514a8fd92d9d0599f115ae854e8`, `winit-wayland`) and wired in
via `[patch."https://github.com/pop-os/winit.git"]` in the root `Cargo.toml`.
Everything except `Cargo.toml` and `request_surface_size` in
`src/window/state.rs` is byte-identical to upstream. Upstream's README is
`UPSTREAM-README.md`.

`Cargo.toml` is the manifest `cargo vendor` writes for this crate (workspace
fields filled in), with the sibling path dependencies pointed back at the
winit git repository and upstream's lints allowed, as Cargo does for any git
dependency.

## Why

`request_surface_size` ignored every request while the last configure
carried a maximized, fullscreen or any tiled state. cosmic-comp marks every
floating window tiled on all four edges when its "clip floating windows"
appearance setting is on (the default), to round its corners
(`src/shell/element/window.rs` in cosmic-comp). So on COSMIC no window could
resize itself, and the previewer could not fit its window to each file.

## The patch

`request_surface_size` refuses only while maximized or fullscreen. A window
with tiled states alone sets its new window geometry and buffer size. With
the protocol trace (`WAYLAND_DEBUG=client`) on cosmic-comp the request is
followed by `set_window_geometry` at the new size and a buffer to match, and
the compositor shows the window at that size with no counter-configure.

A window in a real tiling layout gets the same tiled states, so it now
sends its size request too; the compositor's configures still decide its
size there. That case is untested.
