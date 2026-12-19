# cosmic-ext-previewer

**Quick Preview for the COSMIC™ desktop.** Open a file and see it right away: 3D models you can spin, G-code with its print picture, video and audio that play, fonts set in their own type, PDFs, photos, SVG, camera RAW, Markdown, code, tables and archive contents. One small native app, no browser engine, built with libcosmic so it looks and feels like the rest of your desktop.

![STEP, STL and 3MF models, a WOFF2 font, a video and a 3MF plate in cosmic-ext-previewer](docs/images/viewers.png)

It also teaches your file manager new tricks. Install the package and COSMIC™ Files shows real thumbnails for 3D models, G-code, web fonts, HEIC, AVIF, JPEG XL and camera RAW photos, in the grid and in the details pane.

![COSMIC Files showing an STL thumbnail in the file list and a large preview in the details pane](docs/images/cosmic-files.png)

## Why

COSMIC Files shows a generic icon for most of the files a maker, designer or developer deals with every day. If you print, model or ship fonts, you know the routine: open a slicer, a CAD tool or a font manager just to see what a file is. cosmic-ext-previewer answers "what is this?" in about a second, then gets out of the way.

## Not just for COSMIC

It's built for the COSMIC™ desktop, but most of it works anywhere:

- **The previewer** runs on any Linux desktop, Wayland or X11: GNOME, KDE Plasma, Xfce, Sway and others.
- **Open With** lists it in any file manager that reads standard desktop files.
- **Thumbnails** (`.deb` only) also appear in GNOME Files, Nemo, Caja, and Thunar with Tumbler. KDE Dolphin uses its own thumbnail system, so not there.
- **Only Alt+Space quick preview** needs COSMIC™ Files.

## What it shows

Every format below opens in the previewer. **Thumbnail** means the package also draws file-manager thumbnails for it; formats marked "system" get thumbnails from your desktop's own thumbnailers.

### 3D models and 3D printing

| Format | Extensions | Preview | Thumbnail |
|--------|------------|---------|-----------|
| STL | `.stl` (binary and ASCII) | Shaded model you can rotate and zoom; `w` for wireframe | ✓ |
| 3MF | `.3mf`, `.gcode.3mf` | The model; sliced files without a mesh show their plate picture | ✓ |
| STEP | `.step`, `.stp` | Tessellated by OpenCASCADE, upright and smooth-shaded | ✓ |
| glTF | `.gltf`, `.glb` | Geometry (no textures or animation) | ✓ |
| OBJ | `.obj` | Geometry (no materials or textures) | ✓ |
| PLY | `.ply` (ASCII and binary) | Geometry | ✓ |
| G-code | `.gcode`, `.gco`, `.bgcode` | The picture your slicer embedded, plus slicer, print time, filament and layer height. No picture: the first lines as text | ✓ |

### Images

| Format | Extensions | Preview | Thumbnail |
|--------|------------|---------|-----------|
| Common images | `.png`, `.jpg` / `.jpeg`, `.webp`, `.gif`, `.bmp`, `.tif` / `.tiff`, `.ico`, `.tga` | Zoom and fit | system |
| Animated images | `.gif`, animated `.webp`, APNG `.png` | Plays with the file's own timing | system |
| HEIC / HEIF, AVIF | `.heic`, `.heif`, `.avif` | Zoom and fit | ✓ |
| JPEG XL | `.jxl` | Zoom and fit | ✓ |
| SVG | `.svg`, `.svgz` | Redrawn sharp at every zoom; nothing outside the file is loaded | system |
| Camera RAW | `.cr2`, `.cr3`, `.nef`, `.nrw`, `.arw`, `.sr2`, `.srf`, `.orf`, `.rw2`, `.raf`, `.dng`, `.pef`, `.srw` | The full-size JPEG the camera embedded, turned upright; the sensor data isn't developed | ✓ |
| HDR and Netpbm | `.hdr`, `.pbm` / `.pgm` / `.ppm` | Zoom and fit | system |

### Documents and text

| Format | Extensions | Preview | Thumbnail |
|--------|------------|---------|-----------|
| PDF | `.pdf` | Page turning (`,` / `.`) and zoom | system |
| Markdown | `.md`, `.markdown` | Rendered headings, lists, quotes, code and tables; links shown, never followed; `m` shows the source | — |
| Source code and config | Rust, C/C++, Python, JavaScript, Go, Java, shell, TOML, YAML, JSON and 200+ more | Syntax colors that follow the light or dark theme | — |
| Tables | `.csv`, `.tsv` (comma, tab, semicolon or pipe) | Aligned columns, bold header; first 200 rows and 40 columns | — |
| Plain text | logs, notes, any other text | Scrollable text | — |

### Office documents

| Format | Extensions | Preview | Thumbnail |
|--------|------------|---------|-----------|
| Spreadsheets | `.xlsx`, `.xlsm`, `.xls`, `.ods` | Each sheet as a table with tabs (`,` / `.`); formulas show their last computed values; first 200 rows and 40 columns | ✓ (not `.xls`) |
| Word processing | `.docx`, `.odt`, `.rtf`, `.doc` | With LibreOffice: the real pages, each shown whole (`f` fits the width). Without: the text with its headings, lists and tables | ✓ (`.docx`, `.odt` carrying a picture of themselves) |
| Presentations | `.pptx`, `.odp`, `.ppt` | With LibreOffice: the real slides, turned with `,` / `.`. Without: each slide's text, or the picture the file carries | ✓ (`.pptx`, `.odp` carrying a picture of themselves) |

LibreOffice is optional and only used for word-processing files and presentations. The first preview of a file takes a few seconds; later ones come from a cache. Without LibreOffice, `.doc`, `.ppt` and `.rtf` files show an info card. Thumbnails never start LibreOffice.

### Video, audio and fonts

| Format | Extensions | Preview | Thumbnail |
|--------|------------|---------|-----------|
| Video | Whatever your GStreamer plugins play: `.mp4`, `.webm`, `.mkv`, `.mov`, `.avi`… | Playback with seeking (`p`, `Left` / `Right`) | system |
| Audio | `.mp3`, `.ogg`, `.opus`, `.flac`, `.wav`, `.m4a`… | Playback, album art and tags | system |
| Fonts | `.ttf`, `.otf`, `.ttc`, `.woff`, `.woff2` | A specimen set in the font itself | ✓ (WOFF2; others: system) |

### Archives

| Format | Extensions | Preview | Thumbnail |
|--------|------------|---------|-----------|
| ZIP | `.zip` | Name, size and date of each entry plus a total, first 1000 entries. Nothing is extracted | — |
| 7-Zip | `.7z` | Same | — |
| Tar | `.tar`, `.tar.gz` / `.tgz`, `.tar.bz2` / `.tbz2`, `.tar.xz` / `.txz`, `.tar.zst` / `.tzst` | Same | — |

### Everything else

Any other file shows a card with its name, type, size and modified date.

### Not supported yet

- **More archives:** RAR, password-protected archives, and a bare `.gz` / `.xz` / `.bz2` file that isn't a tar.
- **More 3D:** textures and materials, Blender `.blend`, FBX, DXF / DWG drawings, and a drawn G-code toolpath.
- **Books:** EPUB, MOBI and comics (CBZ / CBR).
- **More images:** OpenEXR and DDS.
- **Developing RAW photos:** only the embedded preview is shown.

Missing something you use? [Open an issue](https://github.com/prestonbrown/cosmic-ext-previewer/issues) with a sample file.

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
flatpak run io.github.prestonbrown.cosmic-ext-previewer <file>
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
- **Window size:** the window sizes itself to each file you show: a picture at its own size, a page page-shaped, text about 100 columns wide. It never covers more than 90% of the screen. Make it bigger or smaller (drag an edge, or `Ctrl+=` / `Ctrl+-`) and the next files open bigger or smaller by the same amount, each in its own shape.
- **On COSMIC** the preview from COSMIC Files floats in the middle of the screen, above other windows, and stays centered as it resizes. It has no taskbar or Alt+Tab entry and cannot be moved.

| Key | Action |
|-----|--------|
| `Space` / `Esc` | Close |
| `Ctrl+=` / `Ctrl+-` | Make the window bigger / smaller |
| `Ctrl+0` | Back to the file's own size |
| `F11` | Fill the screen (the COSMIC Files preview); `Esc` leaves it |
| `Up` / `Down` | Previous / next file in the folder |
| `PgUp` / `PgDn` | Jump five files back / ahead |
| `+` / `-` | Zoom in / out |
| `f` | Fit image to window; on a page, switch between whole page and full width |
| Drag | Rotate a model |
| Scroll | Zoom a model |
| `w` | Wireframe on / off |
| `m` | Markdown: rendered / source |
| `r` | Reset the view |
| `,` / `.` | Previous / next page, slide or sheet |
| `p` | Play / pause |
| `Left` / `Right` | Seek back / forward 5 s |

## Quick preview with Alt+Space in COSMIC™ Files (experimental)

New in 0.2 and not yet tested on many desktops: reports welcome.

Select a file in COSMIC™ Files and press **Alt+Space**: the preview opens. Press Alt+Space again, or Space or Esc in the preview, to close it. `Up` / `Down` step through the folder as usual.

Turn it on once, as your own user (the package does not change your settings):

```
cosmic-ext-previewer --install-shortcut
```

`cosmic-ext-previewer --remove-shortcut` turns it off again, whatever key it uses.

Alt+Space is the default, but it is a common launcher key:
- KRunner, Albert, Ulauncher and Raycast-style launchers all use it.
- Pick another key: `cosmic-ext-previewer --install-shortcut Super+Shift+Space`.
- Use Super, Ctrl, Alt and Shift plus a key, such as `Ctrl+Alt+Space`.
- A key already bound is refused, and the message names what holds it.
- A key with no Super, Ctrl or Alt is refused: it would be taken from typing.
- Any key you pick is global while installed, in every app.

Or add it by hand: **Settings → Input Devices → Keyboard → Keyboard shortcuts → Custom shortcuts → Add shortcut**, command `cosmic-ext-previewer --quick-preview`, key Alt+Space. Any other key works too.

Good to know:
- COSMIC™ Files has no way to tell other apps what is selected, so quick preview copies the selection (Ctrl+C) and reads it from the clipboard.
- Your clipboard is put back right after. A password-manager secret, or more than 32 MB of copied data, is cleared instead.
- After a quick preview, Num Lock, Caps Lock and the active keyboard layout may reset (a side effect of how the COSMIC™ desktop handles the simulated key press).
- If you use the Sextant launcher, the shortcut first runs `cosmic-ext-sextant preview`. While Sextant is open, the key previews the file selected there and nothing is copied. Without Sextant, nothing changes.
- In other apps, the shortcut key does nothing while it is installed.
- The COSMIC™ desktop only. On other desktops `--quick-preview` does nothing; use your file manager's own preview key.

## Built to be safe with strange files

A previewer opens whatever you point it at, including files from the internet. cosmic-ext-previewer is written in Rust and treats every file as hostile:
- Size, triangle, memory and time limits on every loader.
- STEP files are converted in a separate helper process that is killed when you move on or it runs too long.
- Archives inside 3MF, WOFF2 and office files are checked against zip bombs and decompression bombs.
- Archive listings read only headers, stop after 5 seconds or 512 MB of unpacked stream, and never write to disk. Deeply nested Markdown is shown as text instead of being rendered.
- LibreOffice runs headless with its own profile and macros off, and is killed when you move on or after 30 s.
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
