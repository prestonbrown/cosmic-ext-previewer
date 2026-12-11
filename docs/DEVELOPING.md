# Developing cosmic-previewer

Build options, packaging, the thumbnailer and the D-Bus interface. For what the app does and how to install it, see the [README](../README.md).

## Build

```
cargo build --release
```

### Viewer features

`pdf`, `heic` and `media` are enabled by **default**. Build with
`--no-default-features` to slim the binary (the corresponding formats then
fall back to the info card):

```
cargo build --release --no-default-features
```

| Feature | Adds | Library |
|---------|------|---------|
| `pdf` | PDF viewer (page turn + zoom; zoomed pages grow past the window and scroll) | **Bundled**: a pinned [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) build (Apache-2.0/BSD) is downloaded at build time, embedded in the executable, and extracted to `~/.cache/cosmic-previewer/` at runtime — no system libpdfium needed |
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

glTF (`.gltf`, `.glb`) is always built in: geometry only (all scenes and node
transforms flattened into one gray-shaded mesh; materials and textures are
ignored). External `.bin` buffers must sit next to the `.gltf`.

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

`cosmic-previewer --thumbnail <input> <output.png> <size>` draws one still image with no
window, no D-Bus and no GPU, writes a PNG of at most `size` x `size` pixels, and exits 0. On
any failure (unreadable file, over a limit, over the time limit) it exits non-zero and writes
nothing, so the file manager records a failure and does not retry. `<input>` is a path or a
`file://` URI.

The `.deb` installs `/usr/share/thumbnailers/io.github.prestonbrown.CosmicPreviewer.thumbnailer`
(freedesktop thumbnailer spec), which COSMIC Files and Nautilus read, so these show as
thumbnails in the grid and the details pane:

| Type | Drawn as |
|------|----------|
| STL, STEP, glTF/GLB, 3MF | The mesh in the viewer's three-quarter view on its dark background |
| WOFF2 | "Aa" in the font on a light page |
| HEIC / HEIF | The image, scaled to fit (no installed thumbnailer covers it) |

Video, audio, PDF, SVG, plain images and TTF/OTF/WOFF are left to the thumbnailers that already
handle them. The mode gives up after 5 s (STEP: 8 s, the OpenCASCADE helper is killed) and
reuses the viewer's file-size and triangle caps; STEP uses only the coarse tessellation.
The package also ships a
shared-mime-info entry for `model/step` (`.step`, `.stp`), because shared-mime-info has none and
a `.step` file would otherwise be `text/plain`.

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
  a missing plugin) shows the info card with the reason in a "No preview" row.
  Slim builds (`--no-default-features`) show video and audio as an info card.
- On a host with no audio server, set `COSMIC_PREVIEWER_AUDIO_SINK=fakesink`
  (any GStreamer sink element name works) so playback still runs, silently.

- The first `pdf`-enabled build downloads the ~4 MB pdfium archive (cached
  under `target/`; checksum-verified against the pinned release) and needs
  `curl` or `wget` plus `tar`. For offline builds, point
  `COSMIC_PREVIEWER_PDFIUM_BLOB` at a local `libpdfium.so` / `pdfium.dll` /
  `libpdfium.dylib` and rebuild.
- Targets without a prebuilt pdfium artifact warn at build time and fall
  back to binding a system libpdfium at runtime, if present.

## Packaging

A Debian-native packaging lives in `debian/`; build and install a `.deb` locally:

```
just package
sudo apt install ../cosmic-previewer_0.1.0_amd64.deb
```

- The package is self-contained for PDFs: the pdfium library is embedded in
  the executable (see above). `libheif` and `libgstreamer` are pulled in
  automatically as package dependencies (`${shlibs:Depends}`); the codec
  plugins (`gstreamer1.0-plugins-good`) arrive as Depends so MP3/Ogg/WebM
  play out of the box.
- The first package build needs network access (cargo vendor for the git
  dependencies plus the pdfium blob download); both are cached afterwards.
  For fully offline builds set `COSMIC_PREVIEWER_PDFIUM_BLOB` — see
  `debian/README.source`.
- Installing registers the `.desktop` file's MIME associations (adds
  "Cosmic Previewer" to Open With menus for those formats) but does not
  change any default application associations.

## D-Bus interface

The `.deb` ships a D-Bus session-service activation file
(`/usr/share/dbus-1/services/io.github.prestonbrown.CosmicPreviewer.service`), so
the session bus starts the previewer on demand — no process runs until the
first call.

| What | Name |
|------|------|
| Bus name | `io.github.prestonbrown.CosmicPreviewer` |
| Interface | `io.github.prestonbrown.CosmicPreviewer1` |
| Object path | `/io/github/prestonbrown/CosmicPreviewer` |
| Service entry | `cosmic-previewer --dbus-service` |

`--dbus-service` is a mode flag (parsed before any positional path): the
binary owns the bus name and shows no window until the first `ShowFile`.
Closing the window in service mode emits `Closed` and exits 0; the bus
re-activates the service on the next call. Running `cosmic-previewer <file>`
directly bypasses D-Bus entirely (standalone mode, same viewers/keys).

Methods (all on the interface above):

| Member | In | Out | Semantics |
|--------|----|-----|-----------|
| `ShowFile` | `s uri`, `s parent_handle` | — | Open `uri` (a `file://` URI); replace the preview if one is showing; **toggle-close** if it is the same byte-identical uri. `parent_handle` is **reserved** for future window parenting and must be passed as `""` for now (v1 ignores it) |
| `Close` | — | — | Close the preview if one is showing; no-op (and no exit) otherwise |

Signals (emitted by the service):

| Member | Out | When |
|--------|-----|------|
| `Closed` | — | The preview window closed (Esc/Space, `Close`, or toggle) |
| `NextRequested` / `PrevRequested` | — | `Down` / `Up` pressed while a preview is showing — the caller (file manager) is expected to answer with a `ShowFile` for the sibling |

Quick try with gdbus:

```
gdbus call --session --dest io.github.prestonbrown.CosmicPreviewer \
  --object-path /io/github/prestonbrown/CosmicPreviewer \
  --method io.github.prestonbrown.CosmicPreviewer1.ShowFile '"file:///path/to/pic.png"' '""'
```

### Contract harness

`scripts/dbus-contract.sh` exercises the service side of exactly what
COSMIC Files sends over this interface — `ShowFile` for a new file, a
different file (replace), and the same file (toggle-close), a no-preview
`Close`, and the `Closed` signal captured through the same
path-constrained match rule the file manager installs — entirely
headless, on a private `dbus-run-session` bus and a private Xvfb display
(no GUI session is required or touched). It finishes with a single
summary line: `PASS`, or `SKIP-NEEDS-GUI` on hosts where the preview
window cannot actually open and the toggle therefore cannot close it;
anything else is a contract failure with a nonzero exit.
