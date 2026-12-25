# Developing cosmic-ext-previewer

Build options, packaging, the thumbnailer and the D-Bus interface. To install it, see the [README](../README.md); to use it, the [manual](MANUAL.md).

## Build

```
cargo build --release
```

## Tests

```
just test                 # same as: cargo test --profile test-fast
just test -- <filter>     # one test, or a module such as gui_text
```

- `test-fast` is release optimization (the tests have time limits and render real pages) with incremental compilation, so rebuilding after a one-line edit takes seconds.
- `test-ci` is what GitHub runs: the crate at opt-level 1, dependencies fully optimised. CI has no incremental state, so this keeps its full rebuild short.
- The GUI tests start their own Xvfb and `dbus-daemon`; they need `xvfb`, `xdotool`, `imagemagick` and `x11-utils`. Run them outside a Wayland session, or unset the Wayland variables: `env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET dbus-run-session -- just test`.
- The integration tests are one binary, `tests/it/main.rs`, with one module per former test file. A new file goes in `tests/it/` and gets a `mod` line in `main.rs`; `cargo test --profile test-fast --test it gui_text::` runs one module.
- Each test owns its processes, displays and temp files, so tests share no state. Do not add `std::env::set_var` or process-wide statics to a test; start a child process with `.env(...)` instead.

### Faster linking (optional)

Linking is a small share of a rebuild once the integration tests are one binary. If `mold` and `clang` are installed, put this in `~/.cargo/config.toml` to use them for every project:

```
[target.x86_64-unknown-linux-gnu]
linker = "clang"
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
```

The repository does not commit it: `just vendor` replaces the project's `.cargo/` for the `.deb` build, and a build machine without mold would fail to link. CI sets the same two things through environment variables.

### Viewer features

`pdf`, `heic` and `media` are enabled by **default**. Build with
`--no-default-features` to slim the binary (the corresponding formats then
fall back to the info card):

```
cargo build --release --no-default-features
```

| Feature | Adds | Library |
|---------|------|---------|
| `pdf` | PDF viewer (page turn + zoom; zoomed pages grow past the window and scroll) | **Bundled**: a pinned [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) build (Apache-2.0/BSD) is downloaded at build time, embedded in the executable, and extracted to `~/.cache/cosmic-ext-previewer/` at runtime — no system libpdfium needed |
| `step-occt` (**off by default**) | STEP (`.step`, `.stp`) 3D geometry, assembly placements applied | OpenCASCADE, run in a killable helper process (crate `tridi-step`). Uses a system OpenCASCADE ≥ 7.6 if found, otherwise compiles OpenCASCADE 7.8 from source on the first build (about 15 minutes; needs `cmake` and a C++ compiler; Linux only) |
| `heic` | HEIC/HEIF image decode | System `libheif` ≥ 1.17 (e.g. `libheif-dev` on Debian/Ubuntu, `libheif` on Arch) |
| `media` | Video and audio playback: frames scaled to fit, album art or a tag card for audio, play/pause and ±5 s seek, position / duration | System GStreamer ≥ 1.20 (`libgstreamer1.0-dev` and `libgstreamer-plugins-base1.0-dev` to build; `gstreamer1.0-plugins-base` plus `-good` at runtime, `-bad`/`-libav` for more codecs) |

Two builds, same source:

- **Plain cargo** (`cargo build --release`): `step-occt` is off, so `.step` shows the info card.
- **Debian package** (`just package` / `dpkg-buildpackage`): `debian/rules` builds with
  `--features step-occt`, so the `.deb` previews STEP. It needs `cmake`, `g++` and `make` as
  build dependencies (declared in `debian/control`) and adds about 15 minutes to the first
  build; nothing extra is needed at run time. To package without STEP, drop the flag from
  `debian/rules`. See `debian/README.source`.

Build STEP support yourself with `cargo build --release --features step-occt`. Files are
tessellated in the helper with a 90 s budget, a 4 GB memory cap and a 1.5M-triangle cap; a file
that exceeds the budget with nothing tessellated shows the info card with the
reason. One cut short after some solids arrived shows them under a visible note such as
"partial: 17 of 19 solids complete (triangle limit)".

3MF (`.3mf`, including sliced `.gcode.3mf`) is always built in: geometry only, with
component and build transforms and the production extension's external model files
applied (colors, materials and slicer metadata are ignored). A package with no mesh
shows "no mesh in this 3MF".

Office files are always built in. Spreadsheets (`.xlsx`, `.xlsm`, `.xls`, `.ods`)
show as tables: XLSX and XLS read with `calamine`, ODS with a streaming reader in
`src/viewers/office/sheet.rs` (calamine expands repeated ODS rows and columns into up
to 100 million cells). Each sheet keeps its first 200 rows and 40 columns and counts
the rest; a workbook shows up to 32 sheets. Every zip entry a parser reads whole is
inflated against a 64 MiB cap first (256 MiB per package), the file is capped at
200 MB, and the built-in readers stop after 10 s. The table widget
(`src/viewers/table.rs`) takes plain `Vec<Vec<String>>` rows; the CSV viewer and
tables inside documents use it too, with the same header and numeric-column rules.

Word-processor documents and presentations (`.docx`, `.doc`, `.odt`, `.rtf`, `.pptx`,
`.ppt`, `.odp`) go to LibreOffice when `soffice` or `libreoffice` is on `PATH`
(`COSMIC_EXT_PREVIEWER_SOFFICE` overrides the search; an empty value means "not
installed"). The previewer runs the `soffice.bin` beside the launcher directly,
headless, in its own process group, with a profile of its own under
`~/.cache/cosmic-ext-previewer/office/profiles/` (macros, active content and link updates
off). The process group is killed when the view goes away (another file, the window
closed) or after 30 s; the child also dies with the previewer. The PDF it writes is
cached in `~/.cache/cosmic-ext-previewer/office/`, keyed by path, modification time and
size, and the oldest are evicted past 256 MiB. The built-in preview shows while
LibreOffice works, and stays, with a note, when it fails. Without LibreOffice: DOCX
shows its text (headings, lists, tables), PPTX its embedded thumbnail or each slide's
text, ODT and ODP their embedded thumbnail, DOC, PPT and RTF the info card. Converted
documents open in the PDF viewer as the whole page (`pdf::Fit::Page`), like a PDF; `f`
switches to the width fit. A page is rendered for the pixels it has in the window
(`pdf::render_filling`), and again when the window, the display scale or the zoom changes;
the zoom counts from the fit. One render runs at a time, of at most 8192 px a side and 36 megapixels;
a zoom past that stops at the largest render. The window takes the page's shape before LibreOffice finishes:
`src/viewers/office/page.rs` reads the size the file declares (DOCX `w:pgSz`, PPTX
`p:sldSz`, ODT and ODP the first master page's layout), and otherwise assumes a 16:9 slide
for presentations and the locale's paper (Letter or A4) for documents. A converted page of
another shape sizes the window again.

glTF (`.gltf`, `.glb`) is always built in: geometry only (all scenes and node
transforms flattened into one gray-shaded mesh; materials and textures are
ignored). External `.bin` buffers must sit next to the `.gltf`.

OBJ (`.obj`) and PLY (`.ply`) are always built in: geometry only. OBJ reads `v` and `f`
lines (all index forms, negative indices); PLY reads ASCII and binary (either byte order)
files with any property layout, from the `x`/`y`/`z` properties and the `face` and
`tristrips` lists. Polygons are fanned from their first corner. Both files are read whole
(100 MB cap), stop at 1.5M triangles (shown with a "partial" note), and check for
cancellation every few thousand rows. Neither format says which way is up, so both are
shown Y-up; a model exported Z-up (common for 3D-printing files) lies on its side until
rotated.

G-code (`.gcode`, `.gco`, `.bgcode`) is always built in and is not a mesh viewer: it
shows the picture the slicer embedded (PrusaSlicer, OrcaSlicer, Bambu Studio, Cura and
Creality Print: base64 PNG, JPEG or QOI in `; thumbnail begin WxH LEN` comment blocks;
Prusa's binary G-code: thumbnail blocks), the largest that decodes, with a one-line summary
(slicer, print time, filament, layer height) read from the slicer's comments. Only the first
4 MiB and last 512 KiB of the file are read, so size does not matter. A file with no picture
opens as text (its first 256 KiB). The toolpath is not drawn. The viewer is
`src/viewers/gcode.rs`; the other formats are mesh loaders (`src/viewers/mesh/obj_loader.rs`,
`ply_loader.rs`). A mesh loader is one `MeshLoader` in the `LOADERS` list in
`mesh/loader.rs`.

## Window size

`src/window_fit.rs` decides the window's size; `content_size` in `src/app.rs` says what each viewer shows:

| Content | Window |
|---------|--------|
| Image, animation, video frame, G-code picture, SVG | Its own size (physical pixels / display scale) when it fits, else scaled down with its shape kept; a banner gets a short, wide window |
| PDF, converted document | 85% of the screen tall, shaped like the whole page, which opens whole with its margins (`f`'s width fit trims the side margins inside it) |
| Text, code | 100 columns of the monospace font wide (Markdown 80), the lines' height between 240 and 75% of the screen |
| CSV, spreadsheet | The table's laid-out size, at most 75% of the screen tall |
| 3D model | 4:3, 60% of the screen tall |
| Font, archive, info card, audio | 640x560 |

- Every window stays within 90% of the monitor and at least 360x180. An unknown monitor counts as 1280x800; one reported under 640x480 counts as 640x480.
- The file is opened before the window, so the window is created at the file's size.
- Each file resizes the window once, when its size is known. A raster's size comes from its header, before it decodes; a camera RAW's header does not count, so a RAW is sized by its decoded preview.
- A user resize holds for that file. Later files open at the user's scale: one factor, the geometric mean of the two axes' ratios to the fitted size, so each file keeps its own shape (`window_fit::user_scale`, `scaled`), held to the free area. `Ctrl+=` / `Ctrl+-` resize by 10% and set the scale the same way; `Ctrl+0`, or closing the preview, drops it.
- A compositor that answers a request with a size of its own (a tile, a snapped half) owns the size for the rest of that file. After two files in a row it owns the window, and the app stops asking until the next window.
- A size trimmed to fit the screen (the request's, or a new window's) is the app's, not an override. On Wayland the vendored winit trims requests to the screen's free area itself.
- On X11 each window opens and resizes centered on its monitor's work area, or on the user's spot once they move it (the vendored `iced_winit`). Wayland gives a client no way to place its window, so there it resizes from its top-left corner, where the compositor put it.
- On Wayland, resizing at run time needs the vendored `iced_winit` and `winit-wayland` (see their `README.md`): cosmic-comp marks floating windows tiled (`clip_floating_windows`), which stock winit treats as a reason to ignore size requests. The patched winit still refuses while the layout sizes the window, which it reads from changes in the configured size.
- On Wayland the monitor and scale are kept in `~/.cache/cosmic-ext-previewer/display`, so the first window opens at its file's size instead of resizing in view. Until the backend reports the window's monitor the app keeps asking; a different monitor or scale resizes the file and rewrites the file.
- The monitor size ignores output rotation: winit reports the panel's native mode, with no transform.
- On COSMIC (`XDG_CURRENT_DESKTOP` names it) when the compositor offers layer-shell (it does to unsandboxed clients), the D-Bus preview is a layer-shell overlay (`src/overlay.rs`): no anchor, top layer, keyboard on demand. cosmic-comp centers an unanchored layer surface on its output's free area and centers it again on every `set_size` (smithay's `LayerMap::arrange`). Before sizing it, the app measures the free area with an invisible background surface anchored to every edge, once per overlay: both open on the active output, and later files keep that room. If the compositor closes the measuring surface first, the app fits to the monitor last seen and measures again. The free area is never stored as the monitor in the display memory file.
  - The overlay has no compositor edges, so the app draws grab bands 6 px wide (12 px at the corners). For a drag it spreads the overlay over the free area and draws the window inside it, centered, so the surface stays put under the pointer; on release the overlay takes the dragged size. `window_fit::Drag` turns the pointer into a size: the window changes by twice the pointer's movement, because both edges move.
  - `F11` anchors the overlay to every edge with no exclusive zone (the whole output); `Esc` gives it back its size. An ordinary window has no `F11`: cosmic-comp brings it out of full screen at a size of its own, which the vendored winit then keeps as the layout's.
  - No taskbar or Alt+Tab entry, no moving it, and it opens on the output the user is working on. Flatpak on COSMIC gets no layer-shell (cosmic-comp hides it from sandboxed clients), so there, on other desktops (KDE, sway and Hyprland have layer-shell too) and on X11 the preview is an ordinary window. `COSMIC_EXT_PREVIEWER_OVERLAY=0` forces the ordinary window.
- `COSMIC_EXT_PREVIEWER_TRACE=1` logs each size decision and every size the window reports, with timestamps.

## Image formats

Image decoding goes through `src/app.rs` (`decode_image`, run off the UI thread for large
files, SVG, RAW and JPEG XL):

| Format | Decoder | Notes |
|--------|---------|-------|
| PNG, JPEG, BMP, TIFF, GIF, WebP, ... | the `image` crate | Content-sniffed. GIF, animated WebP and APNG become a frame timeline (`viewers/anim.rs`, capped at 4000 frames and 512 MB decoded) |
| HEIC, HEIF, AVIF | system libheif (`heic` feature) | AVIF needs a libheif AV1 plugin, which Debian's `libheif1` depends on |
| JPEG XL | `jxl-oxide`, pure Rust (`viewers/jxl.rs`) | 200 MB file cap, 150 megapixel cap checked before allocating, 30 s limit; adds about 3.5 MB to the stripped binary |
| SVG, SVGZ | `resvg` / `usvg` (`viewers/svg.rs`) | See below |
| Camera RAW | `viewers/raw.rs`, no decoder | The largest embedded JPEG preview |

### SVG

The file is parsed once; the drawing is rasterised at the window's physical size times the
zoom, off the UI thread, and again whenever the window or zoom changes by more than 2%, so
zooming stays sharp. Limits, all in `viewers/svg.rs`: 20 MB file, 64 MB inflated SVGZ, 512
levels of XML nesting, 300,000 XML nodes, 200,000 drawing nodes, 100 megapixels of embedded
images, an 8192 px / 36 megapixel render, and 10 s each for parsing and rendering. Only
`data:` image URIs load: `<image href>` to a path or URL, and external XML entities, resolve
to nothing. System fonts are used for text. Zoom range is 0.25x to 16x.

### Camera RAW

`viewers/raw.rs` finds the preview without decoding sensor data:

- TIFF-based files (CR2, NEF, NRW, ARW, SR2, SRF, ORF, RW2, DNG, PEF, SRW) are walked by
  IFD for `JPEGInterchangeFormat` pairs, single-strip JPEG data (compression 6 or 7), and
  Panasonic's `JpgFromRaw`, through SubIFDs and the Exif IFD. The IFD0 orientation tag turns
  the picture; without one, the JPEG's own Exif orientation is used.
- CR3 is read as ISO-BMFF: JPEG streams inside `uuid` boxes (previews and thumbnail).
- RAF takes the JPEG offset and length from its header.
- A file whose IFDs list nothing (Olympus keeps previews in its maker note) is searched for
  JPEG streams in its first 64 MB.

Reads are bounded by the file length and 64 MB per preview; IFD walks stop at 64 IFDs, 5 levels
and 2048 entries per IFD, with a visited set; a preview that declares over 150 megapixels is
refused. A raw file with no JPEG preview shows the info card.

## Text-like viewers

All four are always built in and live in `src/viewers/`:

| Module | Registry id | Notes |
|--------|-------------|-------|
| `markdown.rs` | `markdown` | iced's markdown widget (libcosmic `markdown` feature). `text::State` holds the parsed blocks and a source/rendered flag; `m` flips it. A document nesting quotes, lists or indentation past 32 levels is not parsed (the parse tree is recursive) and shows as text with a note. |
| `highlight.rs` | (used by `text`) | syntect grammars and themes through the `two-face` crate (pure-Rust regex, no oniguruma). The grammar comes from the extension, the file name, or the first line. One parse feeds both the OneHalfDark and OneHalfLight themes, so the view follows the desktop theme without re-parsing. Caps: 64 kB, 2000 lines, 2000 bytes per line, 400 ms. Past a cap the rest stays plain. Highlighting adds about 6 MB to the executable together with the other text-like viewers (Markdown, archives, CSV). |
| `table.rs` | `table` | `csv` crate on the first 256 kB. The delimiter is sniffed from the first 20 records (quote-aware). 200 rows and 40 columns are kept; the rest are counted. |
| `archive.rs` | `archive` | By extension only, so `.3mf`, `.docx`, `.xlsx`, `.odt` and `.epub` (zip containers owned by other viewers) never match. Zip reads the central directory; 7z checks the start header against the file size before parsing; tar variants stream headers through a reader limited to 512 MB and 5 s and report a partial listing past that. Pure-Rust decoders (`flate2`, `bzip2`, `lzma-rust2`, `ruzstd`, `sevenz-rust2`). The scan runs off the UI thread. |

`TextViewer` also claims source extensions the MIME database files under
`application/*` (`.go`, `.java`, `.sh`, `.kt`, ...); the list is `SOURCE_EXTENSIONS`
in `text.rs`. Viewers are registered before `TextViewer` so `.md` and `.csv` win the tie.

## Thumbnails in the file manager

`cosmic-ext-previewer --thumbnail <input> <output.png> <size>` draws one still image with no
window, no D-Bus and no GPU, writes a PNG of at most `size` x `size` pixels, and exits 0. On
any failure (unreadable file, over a limit, over the time limit) it exits non-zero and writes
nothing, so the file manager records a failure and does not retry. `<input>` is a path or a
`file://` URI.

The `.deb` installs `/usr/share/thumbnailers/io.github.prestonbrown.cosmic-ext-previewer.thumbnailer`
(freedesktop thumbnailer spec), which COSMIC Files and Nautilus read, so these show as
thumbnails in the grid and the details pane:

| Type | Drawn as |
|------|----------|
| STL, STEP, glTF/GLB, 3MF, OBJ, PLY | The mesh in the viewer's three-quarter view on its dark background |
| G-code (`.gcode`, `.gco`, `.bgcode`) | The picture the slicer embedded, scaled to fit; none means no thumbnail |
| WOFF2 | "Aa" in the font on a light page |
| HEIC / HEIF, AVIF | The image, scaled to fit (no installed thumbnailer covers it). AVIF needs an AV1 decoder plugin for libheif; `libheif1` depends on one |
| JPEG XL | The image, scaled to fit |
| Camera RAW (CR2, CR3, NEF, NRW, ARW, SR2, SRF, ORF, RW2, RAF, DNG, PEF, SRW) | The embedded JPEG preview, upright |
| ODT, ODS, ODP, DOCX, XLSX, XLSM, PPTX | The picture the file carries of itself (`Thumbnails/thumbnail.png`, `docProps/thumbnail.jpeg`); a spreadsheet without one draws its first rows as a grid. LibreOffice is never started for a thumbnail |

Video, audio, PDF, SVG, plain images (PNG, JPEG, WebP, GIF and the other formats gdk-pixbuf handles) and TTF/OTF/WOFF are left to the thumbnailers that already
handle them. The mode gives up after 5 s (STEP: 8 s, the OpenCASCADE helper is killed) and
reuses the viewer's file-size and triangle caps; STEP uses only the coarse tessellation.
The package also ships a
shared-mime-info entry for `model/step` (`.step`, `.stp`), because shared-mime-info has none and
a `.step` file would otherwise be `text/plain`. The same file defines `model/obj` (shared-mime-info
calls `.obj` files `application/x-tgif`), `model/x.ply`, `.gco` as G-code, and
`application/x-bgcode`.

Thumbnails already cached, or recorded as failed, by the file manager are not redrawn; clear
`~/.cache/thumbnails` after installing.

Notes:

- `media` is **default-on** for the same reason as `heic`: a previewer that
  opens images and PDFs but not the video next to them is the surprise, and
  the cost is only a dynamic link against libgstreamer, which `.deb` users
  get automatically (`${shlibs:Depends}`) and which most desktops already
  carry. The Debian package adds the build dependencies and depends on
  the base and good plugin sets. Codecs are never linked: whichever GStreamer
  plugins the host has decide what plays. A file the host cannot decode (or
  a missing plugin) shows the info card with a line saying so; the error itself goes to the log.
  Slim builds (`--no-default-features`) show video and audio as an info card.
- On a host with no audio server, set `COSMIC_EXT_PREVIEWER_AUDIO_SINK=fakesink`
  (any GStreamer sink element name works) so playback still runs, silently.

- The first `pdf`-enabled build downloads the ~4 MB pdfium archive (cached
  under `target/`; checksum-verified against the pinned release) and needs
  `curl` or `wget` plus `tar`. For offline builds, point
  `COSMIC_EXT_PREVIEWER_PDFIUM_BLOB` at a local `libpdfium.so` / `pdfium.dll` /
  `libpdfium.dylib` and rebuild.
- Targets without a prebuilt pdfium artifact warn at build time and fall
  back to binding a system libpdfium at runtime, if present.

## Packaging

A Debian-native packaging lives in `debian/`; build and install a `.deb` locally:

```
just package
sudo apt install ../cosmic-ext-previewer_<version>_amd64.deb
```

- The package is self-contained for PDFs: the pdfium library is embedded in
  the executable (see above). `libheif` and `libgstreamer` are pulled in
  automatically as package dependencies (`${shlibs:Depends}`); the codec
  plugins (`gstreamer1.0-plugins-good`) arrive as Depends so MP3/Ogg/WebM
  play out of the box.
- The first package build needs network access (cargo vendor for the git
  dependencies plus the pdfium blob download); both are cached afterwards.
  For fully offline builds set `COSMIC_EXT_PREVIEWER_PDFIUM_BLOB` — see
  `debian/README.source`.
- Installing registers the `.desktop` file's MIME associations (adds
  "Previewer" to Open With menus for those formats) but does not
  change any default application associations.

### Flatpak

The manifest is `flatpak/io.github.prestonbrown.cosmic-ext-previewer.yml`: the freedesktop 25.08
runtime with the COSMIC base app and the rust-stable SDK extension, like the apps in
pop-os/cosmic-flatpak. libheif and GStreamer come from the runtime; OpenCASCADE is built from the
occt-sys crate and the pinned pdfium archive is a module source, so the build is offline.

```
flatpak install --user flathub org.flatpak.Builder
flatpak run org.flatpak.Builder --user --install-deps-from=flathub --force-clean \
  --repo=flatpak/repo flatpak/build-dir flatpak/io.github.prestonbrown.cosmic-ext-previewer.yml
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
  flatpak/repo cosmic-ext-previewer-<version>-x86_64.flatpak io.github.prestonbrown.cosmic-ext-previewer
```

- After changing `Cargo.lock`, regenerate `flatpak/cargo-sources.json` with
  `flatpak-cargo-generator.py Cargo.lock -o flatpak/cargo-sources.json` from
  [flatpak-builder-tools](https://github.com/flatpak/flatpak-builder-tools/tree/master/cargo).
- After moving the pdfium pin in `build.rs`, update the archive URLs and sha256 in the manifest.
- The first build compiles OpenCASCADE (about 15 minutes); later builds reuse `.flatpak-builder/`.
- The app exports its D-Bus service and the `model/step` MIME entry (flatpak drops the entry's
  magic rule, so detection is by extension). It cannot install the thumbnailer.
- With both the `.deb` and the Flatpak installed, the session bus starts the Flatpak for
  `ShowFile`: flatpak's exports come first in `XDG_DATA_DIRS`.
- The sandbox has its own `/tmp`, so files under the host's `/tmp` do not open.
- `--filesystem=host:ro`: the previewer reads the file it is given and its siblings (Up/Down), and
  D-Bus `ShowFile` carries host paths. The document portal only covers the single file passed
  through Open With.

### AppImage

```
cargo build --release --locked --features step-occt
LINUXDEPLOY=/path/to/linuxdeploy-x86_64.AppImage appimage/build-appimage.sh dist
```

- Needs `appimagetool` on `PATH` (or `APPIMAGETOOL=`), and on the host the packages whose files it
  bundles: `gstreamer1.0-plugins-base`, `-good`, `-bad`, `gstreamer1.0-libav`,
  `libheif-plugin-libde265` and `libheif-plugin-aomdec`.
- The plugin list is `GST_PLUGINS` in the script; `appimage/AppRun` points GStreamer and libheif at
  the bundled copies.
- glibc and graphics drivers come from the host, so the AppImage runs on distributions with a glibc
  at least as new as the build host's (2.39 on Ubuntu 24.04).
- The STEP helper is embedded in the binary and needs nothing in the AppDir.

## D-Bus interface

The `.deb` ships a D-Bus session-service activation file
(`/usr/share/dbus-1/services/io.github.prestonbrown.cosmic-ext-previewer.service`), so
the session bus starts the previewer on demand — no process runs until the
first call. Sextant calls it. The released COSMIC Files does not.

| What | Name |
|------|------|
| Bus name | `io.github.prestonbrown.cosmic-ext-previewer` |
| Interface | `io.github.prestonbrown.cosmic_ext_previewer1` |
| Object path | `/io/github/prestonbrown/cosmic_ext_previewer` |
| Service entry | `cosmic-ext-previewer --dbus-service` |

`--dbus-service` is a mode flag (parsed before any positional path): the
binary owns the bus name and shows no window until the first `ShowFile`.
Closing the window in service mode emits `Closed` and exits 0; the bus
re-activates the service on the next call. Running `cosmic-ext-previewer <file>`
directly bypasses D-Bus entirely (standalone mode, same viewers/keys).

Methods (all on the interface above):

| Member | In | Out | Semantics |
|--------|----|-----|-----------|
| `ShowFile` | `s uri`, `s parent_handle` | — | Open `uri` (a `file://` URI); replace the preview if one is showing; **toggle-close** if it is the same byte-identical uri. `parent_handle` is **reserved** for future window parenting and must be passed as `""` for now (v1 ignores it) |
| `ShowFileWithOptions` | `s uri`, `s parent_handle`, `a{sv} options` | — | `ShowFile` with options; unknown keys are ignored. `handles-navigation` (`b`, default false): the caller answers `NextRequested` / `PrevRequested` itself |
| `Close` | — | — | Close the preview if one is showing; no-op (and no exit) otherwise |

Signals (emitted by the service):

| Member | Out | When |
|--------|-----|------|
| `Closed` | — | The preview window closed (Esc/Space, `Close`, or toggle) |
| `NextRequested` / `PrevRequested` | — | `Down` or `PgDn` / `Up` or `PgUp` pressed in a preview opened with `handles-navigation`; the caller answers with a `ShowFileWithOptions` for the sibling |

Without `handles-navigation` (every `ShowFile` call) the previewer steps through the file's
folder itself, as an ordinary window does, and no navigation signal is sent. A `ShowFile` for
the file it stepped to then toggle-closes, matched by path.

Quick try with gdbus:

```
gdbus call --session --dest io.github.prestonbrown.cosmic-ext-previewer \
  --object-path /io/github/prestonbrown/cosmic_ext_previewer \
  --method io.github.prestonbrown.cosmic_ext_previewer1.ShowFile '"file:///path/to/pic.png"' '""'
```

### Contract harness

`scripts/dbus-contract.sh` exercises the service side of the calls a file
manager sends over this interface — `ShowFile` for a new file, a
different file (replace), and the same file (toggle-close), a no-preview
`Close`, and the `Closed` signal captured through the same
path-constrained match rule a file manager installs — entirely
headless, on a private `dbus-run-session` bus and a private Xvfb display
(no GUI session is required or touched). It finishes with a single
summary line: `PASS`, or `SKIP-NEEDS-GUI` on hosts where the preview
window cannot actually open and the toggle therefore cannot close it;
anything else is a contract failure with a nonzero exit.

## Quick preview (Alt+Space in COSMIC Files)

`cosmic-ext-previewer --quick-preview` previews the file selected in COSMIC Files. COSMIC Files
has no API for its selection, so the mode borrows the clipboard. All of it lives in
`src/quick_preview/`.

0. **Sextant.** Run `cosmic-ext-sextant preview` with a 300 ms limit. Exit 0 means Sextant is showing
   and took the key, previewing its selection if that is a file: stop, touching neither focus nor
   clipboard. Anything else (missing, non-zero, timeout) continues. Sextant's layer-shell surface is not a toplevel, so Files can still
   look focused while the user types in Sextant.
1. **Toggle.** Call `Close` on `io.github.prestonbrown.cosmic-ext-previewer.QuickPreview`
   (interface `io.github.prestonbrown.cosmic_ext_previewer.QuickPreview1`, path
   `/io/github/prestonbrown/cosmic_ext_previewer/QuickPreview`). If a quick preview window owns the
   name, it closes and this process exits. Otherwise the same for the service's own `Close`,
   without starting the service, which covers a preview opened by Sextant or a file manager.
2. **Focus check.** If the activated toplevel is not `com.system76.CosmicFiles`, exit 0
   having touched nothing. This waits for cosmic-comp's next refresh, which it runs at
   most every 150 ms.
3. **Save the clipboard.** Every offered type, read in parallel, 300 ms budget.
4. **Ctrl+C** through a virtual keyboard with a two-key keymap.
5. **Read the copy.** Wait up to 1 s for the new selection, read `text/uri-list` (else
   `text/plain`), take the first path. A path that does not exist opens nothing.
6. **Restore.** Hand the saved types to a detached `cosmic-ext-previewer --hold-clipboard`,
   which owns the clipboard until something else is copied. An empty clipboard, a
   password-manager secret (`x-kde-passwordManagerHint`) or over 32 MB is cleared instead.
   If Files never answered Ctrl+C, nothing changed and nothing is restored.
7. **Preview.** The standalone window (local `Up` / `Down` navigation), which owns the
   QuickPreview bus name for its lifetime.

Protocols, all offered by cosmic-comp to any unsandboxed client since epoch 1.0:

| Step | Protocol |
|------|----------|
| Focused app | `ext_foreign_toplevel_list_v1` (app_id) + `zcosmic_toplevel_info_v1` v2+ (`activated`) |
| Clipboard | `ext_data_control_v1` (no focus needed) |
| Ctrl+C | `zwp_virtual_keyboard_v1` |

Why the virtual keyboard: it needs no prompt and no setup. The RemoteDesktop portal asks
for consent (and its dialog takes focus from Files); `/dev/uinput` would need device
access that no package should grant every process. On cosmic-comp the first virtual
key swaps the seat to the virtual keyboard's keymap and the next physical key swaps the
configured one back with a fresh xkb state.

Shortcut install:
- `--install-shortcut [KEY]` (default `Alt+Space`; `Super+Shift+Space` form, any modifier order
  and case) adds `(modifiers: [Alt], key: "space", description: …): Spawn("<this executable> --quick-preview")`
  to `$XDG_CONFIG_HOME/cosmic/com.system76.CosmicSettings.Shortcuts/v1/custom`, the file
  Settings writes custom shortcuts to. `--remove-shortcut` takes it out.
- Every other entry is kept as its raw RON text, so actions this code doesn't know
  survive. The write is atomic (temp file + rename); running it twice changes nothing.
- It refuses when KEY is already bound in `custom` or in the system `defaults`, naming the
  action and offering `Super+Shift+Space` / `Ctrl+Alt+Space` when free. A key with no
  modifier or only Shift is refused: it would be taken from typing everywhere.
- With no KEY, an existing quick preview entry keeps its key (the user may have moved it in
  Settings) and only gets the current executable path. With a KEY it moves to that key.
- The `.deb` never writes per-user config: users run `--install-shortcut` themselves.

Trace a run with timestamps:

```
COSMIC_EXT_PREVIEWER_TRACE=1 cosmic-ext-previewer --quick-preview
```

`cargo run --example quick_preview_probe` prints what quick preview sees (focused app_id, every
toplevel, the clipboard's types) without touching anything.

### Manual test

Needs a real COSMIC session, because it involves COSMIC Files and the shortcut. The floating preview
alone also works in a cosmic-comp nested in another compositor (`COSMIC_BACKEND=winit`), with keys
sent by `wtype` to the nested one.

1. `cargo build --release`, then `./target/release/cosmic-ext-previewer --install-shortcut`.
2. Copy some text in another app. In COSMIC Files select a file (one with a space in its
   name too), press Alt+Space: the preview opens.
3. Press Alt+Space again: it closes. Open it again and close with Space, then Esc.
4. Paste in a text editor: the text from step 2, not the file. Ctrl+V in Files pastes
   nothing new either.
5. Select several files: the first one opens. Select nothing: nothing opens.
6. Press Alt+Space in a terminal: nothing happens (no `^C`).
7. `./target/release/cosmic-ext-previewer --remove-shortcut`.
