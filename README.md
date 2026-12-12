# cosmic-ext-previewer

**Quick Preview for the COSMIC™ desktop.** Open a file and see it right away: 3D models you can spin, G-code with its print picture, video and audio that play, fonts set in their own type, PDFs, photos, SVG, camera RAW, Markdown, code, tables and archive contents. One small native app, no browser engine, built with libcosmic so it looks and feels like the rest of your desktop.

![STEP, STL and 3MF models, a WOFF2 font, a video and a 3MF plate in cosmic-ext-previewer](docs/images/viewers.png)

It also teaches your file manager new tricks. Install the package and COSMIC™ Files shows real thumbnails for 3D models, G-code, web fonts, HEIC, AVIF, JPEG XL and camera RAW photos, in the grid and in the details pane.

![COSMIC Files showing an STL thumbnail in the file list and a large preview in the details pane](docs/images/cosmic-files.png)

## Why

COSMIC Files shows a generic icon for most of the files a maker, designer or developer deals with every day. If you print, model or ship fonts, you know the routine: open a slicer, a CAD tool or a font manager just to see what a file is. cosmic-ext-previewer answers "what is this?" in about a second, then gets out of the way.

## What it shows

| Kind | Formats | What you get |
|------|---------|--------------|
| 3D models | STL, 3MF, STEP, glTF / GLB, OBJ, PLY | Smooth-shaded, anti-aliased, upright model you can rotate and zoom. Sliced `.gcode.3mf` files show their plate picture. |
| G-code | `.gcode`, `.gco`, `.bgcode` | The preview picture your slicer saved in the file, with the slicer, print time, filament and layer height underneath. Files with no picture show their first lines. |
| Video and audio | Anything your GStreamer plugins play (MP4, WebM, MKV, MP3, Ogg, FLAC…) | Playback with play/pause and seeking; album art and tags for audio |
| Fonts | TTF, OTF, TTC, WOFF, WOFF2 | A specimen drawn in the font itself |
| Documents | PDF | Page turning and zoom |
| Images | PNG, JPEG, WebP, GIF, HEIC / HEIF, AVIF, JPEG XL, BMP, TIFF and more | Zoom and fit |
| Animated images | GIF, animated WebP, APNG | Plays in a loop with the file's own frame timing |
| Vector images | SVG, SVGZ | Drawn at the window's size and redrawn sharp when you zoom; nothing outside the file is loaded |
| Camera RAW | CR2, CR3, NEF, NRW, ARW, SR2, ORF, RW2, RAF, DNG, PEF, SRW | The full-size JPEG preview the camera embedded, turned upright by its orientation; the sensor data is not developed |
| Markdown | `.md`, `.markdown` | Rendered headings, emphasis, lists, quotes, code blocks and tables. Links are shown but never followed, images show as their alt text. `m` switches to the source. |
| Source and config | Rust, C/C++, Python, JavaScript, Go, Java, shell, TOML, YAML, JSON, and 200+ more, by extension or first line | Syntax colors that follow the light or dark theme. Only the first 64 kB / 2000 lines are colored, the rest stays plain. |
| Tables | CSV, TSV (comma, tab, semicolon or pipe separated) | Bold header, aligned columns, numbers right-aligned. Shows 200 rows and 40 columns, then says how many more; wide tables scroll sideways. |
| Archives | ZIP, TAR, TAR.GZ / TGZ, TAR.BZ2, TAR.XZ, TAR.ZST, 7Z | Name, size and modified date per entry plus a total, first 1000 entries. Read from the headers only, nothing is extracted. |
| Text | Logs, notes, anything else text | Scrollable text |
| Everything else | — | A card with name, type, size and modified date |

Thumbnails in the file manager: STL, 3MF, STEP, glTF / GLB, OBJ, PLY, G-code, WOFF2, HEIC, AVIF, JPEG XL and camera RAW.

![Thumbnails of STL and STEP parts drawn by cosmic-ext-previewer](docs/images/thumbnails.png)

## Install

### Debian, Ubuntu, Pop!_OS (24.04 or newer)

Download the `.deb` from the [latest release](https://github.com/prestonbrown/cosmic-ext-previewer/releases/latest), then:

```
sudo apt install ./cosmic-ext-previewer_*_amd64.deb
```

Close and reopen COSMIC Files to pick up the new thumbnails. If a folder still shows placeholders for files it tried before, clear `~/.cache/thumbnails/fail` and reopen it.

### Flatpak (any distribution)

Download `cosmic-ext-previewer-*-x86_64.flatpak` from the [latest release](https://github.com/prestonbrown/cosmic-ext-previewer/releases/latest), then:

```
flatpak install --user ./cosmic-ext-previewer-*-x86_64.flatpak
flatpak run io.github.prestonbrown.CosmicExtPreviewer <file>
```

The Flatpak is a viewer only: no thumbnails in the file manager, which only the `.deb` can install. It reads your files read-only.

### AppImage (any distribution with glibc 2.39 or newer)

Download `cosmic-ext-previewer-*-x86_64.AppImage` from the [latest release](https://github.com/prestonbrown/cosmic-ext-previewer/releases/latest), then:

```
chmod +x cosmic-ext-previewer-*-x86_64.AppImage
./cosmic-ext-previewer-*-x86_64.AppImage <file>
```

The AppImage is a viewer only: no thumbnails in the file manager and no Open With entry unless you add one yourself.

### From source

```
cargo build --release
./target/release/cosmic-ext-previewer <file>
```

A plain cargo build leaves out STEP, which needs OpenCASCADE. Add `--features step-occt` to include it (the first build compiles OpenCASCADE, about 15 minutes). The `.deb` includes it. Build options and dependencies are in [docs/DEVELOPING.md](docs/DEVELOPING.md).

## Use

- **From COSMIC Files:** right-click a file → Open With → Previewer.
- **From a terminal:** `cosmic-ext-previewer <file>`.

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

## Quick preview with Alt+Space in COSMIC™ Files (experimental)

New in 0.2 and not yet tested on many desktops: reports welcome.

Select a file in COSMIC™ Files and press **Alt+Space**: the preview opens. Press Alt+Space again, or Space or Esc in the preview, to close it. `Up` / `Down` step through the folder as usual.

Turn it on once, as your own user (the package does not change your settings):

```
cosmic-ext-previewer --install-shortcut
```

`cosmic-ext-previewer --remove-shortcut` turns it off again.

Or add it by hand: **Settings → Input Devices → Keyboard → Keyboard shortcuts → Custom shortcuts → Add shortcut**, command `cosmic-ext-previewer --quick-preview`, key Alt+Space. Any other key works too.

Good to know:
- COSMIC™ Files has no way to tell other apps what is selected, so quick preview copies the selection (Ctrl+C) and reads it from the clipboard.
- Your clipboard is put back right after. A password-manager secret, or more than 32 MB of copied data, is cleared instead.
- After a quick preview, Num Lock, Caps Lock and the active keyboard layout may reset (a side effect of how the COSMIC™ desktop handles the simulated key press).
- In other apps, Alt+Space does nothing while the shortcut is installed.
- The COSMIC™ desktop only. On other desktops `--quick-preview` does nothing; use your file manager's own preview key.

## Built to be safe with strange files

A previewer opens whatever you point it at, including files from the internet. cosmic-ext-previewer is written in Rust and treats every file as hostile:
- Size, triangle, memory and time limits on every loader.
- STEP files are converted in a separate helper process that is killed when you move on or it runs too long.
- Archives inside 3MF and WOFF2 files are checked against zip bombs and decompression bombs.
- Archive listings read only headers, stop after 5 seconds or 512 MB of unpacked stream, and never write to disk. Deeply nested Markdown is shown as text instead of being rendered.
- A file it can't show gets an info card with the reason, never a hang.

## Status

Version 0.2: in daily use on Pop!_OS 24.04 with the COSMIC™ desktop, amd64. Alt+Space quick preview is new and experimental. Bug reports with a sample file are very welcome.

Not yet:
- Panning a model, and zooming toward the pointer.
- A COSMIC Store / Flathub listing (a Flatpak bundle is on the releases page).
- Arm64 packages.

## How it's built

This project was written with substantial help from AI coding tools, reviewed and tested by a human. It's an independent project, not affiliated with System76 or the COSMIC project.

## License

GPL-3.0-only. See [LICENSE](LICENSE). Bundled third-party components and their licenses are listed in [THIRD-PARTY.md](THIRD-PARTY.md).
