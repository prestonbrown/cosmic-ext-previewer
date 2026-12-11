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
| HEIC / HEIF, AVIF | The image, scaled to fit (no installed thumbnailer covers it). AVIF needs an AV1 decoder plugin for libheif; `libheif1` depends on one |
| JPEG XL | The image, scaled to fit |
| Camera RAW (CR2, CR3, NEF, NRW, ARW, SR2, SRF, ORF, RW2, RAF, DNG, PEF, SRW) | The embedded JPEG preview, upright |

Video, audio, PDF, SVG, plain images (PNG, JPEG, WebP, GIF and the other formats gdk-pixbuf handles) and TTF/OTF/WOFF are left to the thumbnailers that already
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
