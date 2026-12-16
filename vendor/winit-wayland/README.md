# winit-wayland (vendored patch)

Vendored from pop-os/winit tag `cosmic-0.14`
(`71ce08c043814514a8fd92d9d0599f115ae854e8`, `winit-wayland`) and wired in
via `[patch."https://github.com/pop-os/winit.git"]` in the root `Cargo.toml`.
Everything except `Cargo.toml` and `src/window/state.rs` (the `sizing`
field, set in `configure`, read in `request_surface_size`, and the `Sizing`
type with its tests at the end) is byte-identical to upstream. Upstream's README is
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

`request_surface_size` refuses while maximized or fullscreen, and while the
compositor's layout sizes the window. Tiled states alone do not refuse it.

Telling a floating window marked tiled from a real tile: the xdg states are
the same (cosmic-comp sets all four tiled edges in both cases), so the patch
looks at the configured size instead (`Sizing` in `src/window/state.rs`).

- A configure that lets the client pick (0x0) records the client's size.
- A floating window's configures repeat the size the client (or the user,
  by dragging its edge) chose.
- A configure with any other size is the layout placing the window (a tile,
  a snapped half): the window takes no size request until a configure gives
  back the size the client chose.
- A drag on a floating window is the user's choice; a drag on a tile's
  border leaves the layout in charge.

Accepted requests send `set_window_geometry` at the new size and a buffer to
match; cosmic-comp shows the window at that size with no counter-configure
(checked with `WAYLAND_DEBUG=client`). On a nested cosmic-comp with autotile
on, a request sent before the first tile configure is replaced by the tile's
size, and the window keeps the tile.
