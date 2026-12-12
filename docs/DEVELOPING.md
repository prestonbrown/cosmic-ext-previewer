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

Office files are always built in. Spreadsheets (`.xlsx`, `.xlsm`, `.xls`, `.ods`)
show as tables: XLSX and XLS read with `calamine`, ODS with a streaming reader in
`src/viewers/office/sheet.rs` (calamine expands repeated ODS rows and columns into up
to 100 million cells). Each sheet keeps its first 200 rows and 40 columns and counts
the rest; a workbook shows up to 32 sheets. Every zip entry a parser reads whole is
inflated against a 64 MiB cap first (256 MiB per package), the file is capped at
200 MB, and the built-in readers stop after 10 s. The table widget
(`src/viewers/table.rs`) takes plain `Vec<Vec<String>>` rows, so other tabular
viewers can use it.

Word-processor documents and presentations (`.docx`, `.doc`, `.odt`, `.rtf`, `.pptx`,
`.ppt`, `.odp`) go to LibreOffice when `soffice` or `libreoffice` is on `PATH`
(`COSMIC_PREVIEWER_SOFFICE` overrides the search; an empty value means "not
installed"). The previewer runs the `soffice.bin` beside the launcher directly,
headless, in its own process group, with a profile of its own under
`~/.cache/cosmic-previewer/office/profiles/` (macros, active content and link updates
off). The process group is killed when the view goes away (another file, the window
closed) or after 30 s; the child also dies with the previewer. The PDF it writes is
cached in `~/.cache/cosmic-previewer/office/`, keyed by path, modification time and
size, and the oldest are evicted past 256 MiB. The built-in preview shows while
LibreOffice works, and stays, with a note, when it fails. Without LibreOffice: DOCX
shows its text (headings, lists, tables), PPTX its embedded thumbnail or each slide's
text, ODT and ODP their embedded thumbnail, DOC, PPT and RTF the info card.

glTF (`.gltf`, `.glb`) is always built in: geometry only (all scenes and node
transforms flattened into one gray-shaded mesh; materials and textures are
ignored). External `.bin` buffers must sit next to the `.gltf`.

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
| ODT, ODS, ODP, DOCX, XLSX, XLSM, PPTX | The picture the file carries of itself (`Thumbnails/thumbnail.png`, `docProps/thumbnail.jpeg`); a spreadsheet without one draws its first rows as a grid. LibreOffice is never started for a thumbnail |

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
