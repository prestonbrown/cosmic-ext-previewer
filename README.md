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
| Images | PNG, JPEG, WebP, GIF (animated), HEIC / HEIF, and more | Zoom and fit |
| Markdown | `.md`, `.markdown` | Rendered headings, emphasis, lists, quotes, code blocks and tables. Links are shown but never followed, images show as their alt text. `m` switches to the source. |
| Source and config | Rust, C/C++, Python, JavaScript, Go, Java, shell, TOML, YAML, JSON, and 200+ more, by extension or first line | Syntax colors that follow the light or dark theme. Only the first 64 kB / 2000 lines are colored, the rest stays plain. |
| Tables | CSV, TSV (comma, tab, semicolon or pipe separated) | Bold header, aligned columns, numbers right-aligned. Shows 200 rows and 40 columns, then says how many more; wide tables scroll sideways. |
| Archives | ZIP, TAR, TAR.GZ / TGZ, TAR.BZ2, TAR.XZ, TAR.ZST, 7Z | Name, size and modified date per entry plus a total, first 1000 entries. Read from the headers only, nothing is extracted. |
| Text | Logs, notes, anything else text | Scrollable text |
| Everything else | — | A card with name, type, size and modified date |

Thumbnails in the file manager: STL, 3MF, STEP, glTF / GLB, WOFF2 and HEIC.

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
| `m` | Markdown: rendered / source |
| `r` | Reset the view |
| `,` / `.` | Previous / next PDF page |
| `p` | Play / pause |
| `Left` / `Right` | Seek back / forward 5 s |

## Built to be safe with strange files

A previewer opens whatever you point it at, including files from the internet. cosmic-previewer is written in Rust and treats every file as hostile:
- Size, triangle, memory and time limits on every loader.
- STEP files are converted in a separate helper process that is killed when you move on or it runs too long.
- Archives inside 3MF and WOFF2 files are checked against zip bombs and decompression bombs.
- Archive listings read only headers, stop after 5 seconds or 512 MB of unpacked stream, and never write to disk. Deeply nested Markdown is shown as text instead of being rendered.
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
