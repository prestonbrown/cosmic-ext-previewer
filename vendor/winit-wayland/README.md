# winit-wayland (vendored patch)

Vendored from pop-os/winit tag `cosmic-0.14`
(`71ce08c043814514a8fd92d9d0599f115ae854e8`, `winit-wayland`) and wired in
via `[patch."https://github.com/pop-os/winit.git"]` in the root `Cargo.toml`.
Everything except `Cargo.toml`, `src/lib.rs` (`USER_SIZED` and
`user_sized()`) and `src/window/state.rs` (the `sizing` field, set in
`configure`, read in `request_surface_size`, and the `Sizing` type with its
tests at the end) is byte-identical to upstream. Upstream's README is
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
reads changes in the configured size instead (`Sizing` in
`src/window/state.rs`). cosmic-comp sets a window's configured size only
when it places it (map, snap, maximize, an output change, a drag); every
other configure (focus, activation) repeats it, so it is often the size the
window opened at.

- A configure that lets the client pick (0x0) records the client's size.
- A configure that repeats the previous configure's size, or carries a size
  the client chose before its latest request, changes nothing: the window
  keeps the size it chose.
- The first configure after the pick may trim the client's size to fit
  where the compositor placed the window: the window takes the trimmed size
  as its own. cosmic-comp keeps a new floating window inside the screen's
  free area (either axis cut to the configure bounds), and cuts the height,
  never the width, of one it cascades below the last window opened. A tile
  narrower than the window at no bound, or shorter on both axes, stays the
  layout's. A tile exactly as wide as the window and shorter looks like a
  cascade and is taken as a trim.
- When the client asked for a new size before that first configure,
  cosmic-comp trimmed the size it saw committed, an older one: such a
  configure is stale, and the window keeps the newer size.
- Any other configure with a new size that is not the one the client chose
  is the layout placing the window (a tile, a snapped half): the window
  takes no size request until a configure gives back the size the client
  chose (unsnap, unmaximize) or the compositor's size from before the
  layout (floating again: cosmic-comp restores the last size it
  configured).
- Every configure of a drag (the resizing state), and the one after it,
  which ends it, is the user's choice; a maximized or fullscreen configure
  never is. cosmic-comp sets the resizing state only on floating windows.
  `winit_wayland::user_sized()` reports whether the latest configure was
  such a choice, so the app can tell a drag from a maximize or tile when it
  sees the resize.
- A request is trimmed to the last configure's bounds, the screen's free
  area, as xdg-shell asks of clients.

cosmic-comp shrinks a new floating window wider or taller than two thirds of
the screen unless the client sets a maximum size, and that shrink would read
as a layout; the app sets a maximum (`MAX_WINDOW` in `src/window_fit.rs`).

A window that opens in a tile and is then floated keeps the tile's size and
stays laid out until the user drags an edge: cosmic-comp maps it at the size
it committed, the tile's, with the same states and bounds as the tile.

Accepted requests send `set_window_geometry` at the new size and a buffer to
match; cosmic-comp shows the window at that size with no counter-configure
(checked with `WAYLAND_DEBUG=client`). On a nested cosmic-comp with autotile
on, a request sent before the first tile configure is replaced by the tile's
size, and the window keeps the tile.
