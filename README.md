# cosmic-previewer

**Quick Look for the COSMIC desktop.** Open a file and see it right away: 3D models you can spin, video and audio that play, fonts set in their own type, PDFs, photos and plain text. One small native app, no browser engine, built with libcosmic so it looks and feels like the rest of your desktop.

![STEP, STL and 3MF models, a WOFF2 font, a video and a 3MF plate in cosmic-previewer](docs/images/viewers.png)

It also teaches your file manager new tricks. Install the package and COSMIC Files shows real thumbnails for 3D models, web fonts and HEIC photos, in the grid and in the details pane.

![COSMIC Files showing an STL thumbnail in the file list and a large preview in the details pane](docs/images/cosmic-files.png)

## Why

COSMIC Files shows a generic icon for most of the files a maker, designer or developer deals with every day. If you print, model or ship fonts, you know the routine: open a slicer, a CAD tool or a font manager just to see what a file is. cosmic-previewer answers "what is this?" in about a second, then gets out of the way.

## What it shows

| Kind | Formats | What you get |
|------|---------|--------------|
| 3D models | STL, 3MF, STEP, glTF / GLB | Smooth-shaded, anti-aliased, upright model you can rotate and zoom. Sliced `.gcode.3mf` files show their plate picture. |
| Video and audio | Anything your GStreamer plugins play (MP4, WebM, MKV, MP3, Ogg, FLAC…) | Playback with play/pause and seeking; album art and tags for audio |
| Fonts | TTF, OTF, TTC, WOFF, WOFF2 | A specimen drawn in the font itself |
| Documents | PDF | Page turning and zoom |
| Spreadsheets | XLSX, XLSM, XLS, ODS | The sheets as tables, with tabs to switch between them; formulas show their last computed values |
| Office documents | DOCX, DOC, ODT, RTF, PPTX, PPT, ODP | With LibreOffice installed: the real pages, turned like a PDF. Without it: the text with its headings, lists and tables, or the picture the file carries of itself |
| Images | PNG, JPEG, WebP, GIF (animated), HEIC / HEIF, and more | Zoom and fit |
| Text | Source code, config files, logs, anything text | Scrollable text |
| Everything else | — | A card with name, type, size and modified date |

Thumbnails in the file manager: STL, 3MF, STEP, glTF / GLB, WOFF2, HEIC, and office files that carry a picture of themselves (ODT, ODS, ODP, and most DOCX, XLSX and PPTX). Spreadsheets without one show their first rows.

LibreOffice is optional. With it installed, Word, Writer, PowerPoint and Impress files show as their real pages; the first preview of a file takes a few seconds, later ones come from a cache.

![Thumbnails of STL and STEP parts drawn by cosmic-previewer](docs/images/thumbnails.png)

## Install

### Debian, Ubuntu, Pop!_OS (24.04 or newer)

Download the `.deb` from the [latest release](https://github.com/prestonbrown/cosmic-previewer/releases/latest), then:

```
sudo apt install ./cosmic-previewer_*_amd64.deb
```

Close and reopen COSMIC Files to pick up the new thumbnails. If a folder still shows placeholders for files it tried before, clear `~/.cache/thumbnails/fail` and reopen it.

### From source

```
cargo build --release
./target/release/cosmic-previewer <file>
```

A plain cargo build leaves out STEP, which needs OpenCASCADE. Add `--features step-occt` to include it (the first build compiles OpenCASCADE, about 15 minutes). The `.deb` includes it. Build options and dependencies are in [docs/DEVELOPING.md](docs/DEVELOPING.md).

## Use

- **From COSMIC Files:** right-click a file → Open With → Cosmic Previewer.
- **From a terminal:** `cosmic-previewer <file>`.

| Key | Action |
|-----|--------|
| `Space` / `Esc` | Close |
| `Up` / `Down` | Previous / next file in the folder |
| `PgUp` / `PgDn` | Jump five files back / ahead |
| `+` / `-` | Zoom in / out |
| `f` | Fit image to window |
| Drag | Rotate a model |
| Scroll | Zoom a model |
| `w` | Wireframe on / off |
| `r` | Reset the view |
| `,` / `.` | Previous / next PDF page or spreadsheet sheet |
| `p` | Play / pause |
| `Left` / `Right` | Seek back / forward 5 s |

## Built to be safe with strange files

A previewer opens whatever you point it at, including files from the internet. cosmic-previewer is written in Rust and treats every file as hostile:
- Size, triangle, memory and time limits on every loader.
- STEP files are converted in a separate helper process that is killed when you move on or it runs too long.
- Archives inside 3MF, WOFF2 and office files are checked against zip bombs and decompression bombs.
- LibreOffice runs headless with its own profile, macros off, and is killed as soon as you move on or after 30 s.
- A file it can't show gets an info card with the reason, never a hang.

## Status

Version 0.1: in daily use on Pop!_OS 24.04 with COSMIC, amd64. Bug reports with a sample file are very welcome.

Not yet:
- Panning a model, and zooming toward the pointer.
- A Flatpak / COSMIC Store build.
- Arm64 packages.

## How it's built

This project was written with substantial help from AI coding tools, reviewed and tested by a human. It's an independent project, not affiliated with System76 or the COSMIC project.

## License

GPL-3.0-only. See [LICENSE](LICENSE). Bundled third-party components and their licenses are listed in [THIRD-PARTY.md](THIRD-PARTY.md).
