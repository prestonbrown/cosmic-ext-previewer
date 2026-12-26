# Previewer manual

Previewer shows a file in a window sized to fit it, and closes with one key. It does not change the file. This manual covers using it; for installing and for what it stores, see the [README](../README.md).

## Contents

- [Opening a preview](#opening-a-preview)
- [Quick preview with Alt+Space](#quick-preview-with-altspace)
- [A preview key on other desktops](#a-preview-key-on-other-desktops)
- [The window](#the-window)
- [Moving through a folder](#moving-through-a-folder)
- [3D models and G-code](#3d-models-and-g-code)
- [Images](#images)
- [Documents, tables and text](#documents-tables-and-text)
- [Video, audio and fonts](#video-audio-and-fonts)
- [Archives and everything else](#archives-and-everything-else)
- [Thumbnails](#thumbnails)
- [Settings](#settings)
- [Keyboard reference](#keyboard-reference)
- [Command line](#command-line)
- [The .deb, Flatpak and AppImage](#the-deb-flatpak-and-appimage)
- [Troubleshooting](#troubleshooting)

## Opening a preview

**The app library.** Click Previewer, then Open a file…, or drop a file onto the window. Ctrl+O, or Open… in the menu, opens another one.

**Open With.** In COSMIC Files or another file manager, right-click a file, choose Open With, then Previewer. If you make Previewer the default app for a type, opening such a file shows it here.

**A terminal.** Run `cosmic-ext-previewer <file>`.

**Alt+Space in COSMIC Files**, once you have [turned it on](#quick-preview-with-altspace).

**A key on GNOME, KDE Plasma, Cinnamon or Xfce**, once you have [set it up](#a-preview-key-on-other-desktops).

**From Sextant.** With the [Sextant](https://github.com/prestonbrown/cosmic-ext-sextant) launcher, select a file in its results and press the same key.

## Quick preview with Alt+Space

This needs the `.deb` and the COSMIC desktop. It is experimental.

Open Previewer from the app library and switch on Quick preview. The same switch is in the menu at the top of the window.

Then select a file in COSMIC Files and press Alt+Space. Press it again, or Space or Escape, to close the preview. With several files selected, the first one is shown.

If Alt+Space already does something, the window says what, and offers Super+Shift+Space or Ctrl+Alt+Space instead.

From a terminal, `cosmic-ext-previewer --install-shortcut` turns it on. To choose the key yourself, name it:

```sh
cosmic-ext-previewer --install-shortcut Super+Shift+Space
```

A key is one or more of Super, Ctrl, Alt and Shift, plus a letter, a digit, F1 to F24 or a name such as Space or Tab. A key that is already bound is refused, and the message says what holds it. So is a key without Super, Ctrl or Alt. Launchers often use Alt+Space, so you may want another.

The switch, or `cosmic-ext-previewer --remove-shortcut`, turns it off.

You can also add the shortcut in COSMIC Settings, under Input Devices, Keyboard, Keyboard shortcuts, Custom shortcuts, with the command `cosmic-ext-previewer --quick-preview`.

Things to know:

- COSMIC Files does not tell other programs what is selected, so Previewer copies the selection and reads it from the clipboard, then puts your clipboard back.
- A clipboard that held a password manager's secret, or more than 32 MB, is emptied instead of restored.
- A clipboard history will record the copied file.
- Num Lock, Caps Lock and the keyboard layout may reset after the key.
- The key works everywhere while installed, but does nothing in apps other than COSMIC Files and Sextant.

## A preview key on other desktops

Outside COSMIC, your file manager can run Previewer on the selected file. These steps use Ctrl+Alt+Space.

- With several files selected, one of them is shown.
- Space or Escape closes the preview.
- With the Flatpak, write `flatpak run io.github.prestonbrown.cosmic-ext-previewer` where a step has `cosmic-ext-previewer`.

### GNOME (Files)

1. Run this in a terminal. It closes any open Files windows.

```sh
mkdir -p ~/.local/share/nautilus/scripts ~/.config/nautilus
cat > ~/.local/share/nautilus/scripts/"Preview with Previewer" <<'EOF'
#!/bin/sh
file=$(printf '%s\n' "$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS" | head -n 1)
[ -n "$file" ] && exec cosmic-ext-previewer "$file"
EOF
chmod +x ~/.local/share/nautilus/scripts/"Preview with Previewer"
echo '<Control><Alt>space Preview with Previewer' >> ~/.config/nautilus/scripts-accels
nautilus -q
```

2. Open Files, select a file and press Ctrl+Alt+Space.

### KDE Plasma (Dolphin)

A key needs Dolphin 26.04 or newer. With an older one, right-click a file and choose Preview with Previewer.

1. Run this in a terminal, then close and reopen Dolphin.

```sh
mkdir -p ~/.local/share/kio/servicemenus
cat > ~/.local/share/kio/servicemenus/previewer.desktop <<'EOF'
[Desktop Entry]
Type=Service
MimeType=all/allfiles;
Actions=preview
X-KDE-Priority=TopLevel

[Desktop Action preview]
Name=Preview with Previewer
Exec=cosmic-ext-previewer %F
EOF
chmod +x ~/.local/share/kio/servicemenus/previewer.desktop
```

2. In Dolphin, open Configure Keyboard Shortcuts from the menu, and search for "Preview with Previewer".
3. Click it, click the button beside Custom, press Ctrl+Alt+Space, then click OK.

### Cinnamon (Nemo)

A key needs Nemo 6.4 or newer. With an older one, right-click a file and choose Preview with Previewer. With nothing selected, the key shows the folder.

1. Run this in a terminal.

```sh
mkdir -p ~/.local/share/nemo/actions ~/.config/nemo
cat > ~/.local/share/nemo/actions/previewer.nemo_action <<'EOF'
[Nemo Action]
Name=Preview with Previewer
Exec=cosmic-ext-previewer %F
Selection=notnone
Extensions=any;
EOF
```

2. Run `nemo-action-layout-editor`.
3. Select Preview with Previewer, click "Click to add a shortcut", press Ctrl+Alt+Space, then click Save.
4. Run `nemo -q`, then open Nemo again.

### Xfce (Thunar)

1. In Thunar, choose Edit, Configure custom actions, then click **+**.
2. Enter the name "Preview with Previewer" and this command:

```sh
cosmic-ext-previewer %F
```

3. Click the Keyboard Shortcut field and press Ctrl+Alt+Space.
4. On the Appearance Conditions tab, check Text, Audio, Video, Image and Other Files, then click OK.

## The window

The window takes the file's shape: a picture at its own size, a page in a window of the page's shape, source code about 100 columns wide. It covers at most 90% of the screen.

Drag an edge, or press Ctrl+= or Ctrl+-, to make it bigger or smaller. The files you step to next open bigger or smaller by the same amount. Ctrl+0 goes back to the file's own size. The size is forgotten when you close the window.

The menu in the header bar holds **Open…**, the **Quick preview** switch (COSMIC only), **Keyboard shortcuts…** and **About Previewer…**.

![A Markdown file with the Keyboard shortcuts page open beside it](images/shortcuts.png)

**The floating preview.** On COSMIC, a preview opened from Sextant, or by another program over D-Bus, floats in the middle of the screen above other windows. It has no menu and no taskbar entry, and it cannot be moved. F11 fills the screen with it, and Escape goes back.

## Moving through a folder

Up and Down show the previous and next file in the same folder. Page Up and Page Down jump five files, and do nothing when fewer than five are left. Files are in name order, with capital letters before small ones, and hidden files are included. Folders are skipped.

They work in the floating preview too, unless the program that opened it steps through the files itself.

## 3D models and G-code

| Format | Extensions | What you see |
|---|---|---|
| STL | `.stl`, binary or text | The model |
| 3MF | `.3mf`, `.gcode.3mf` | The model. A sliced file with no model shows its plate picture |
| STEP | `.step`, `.stp` | The solids, with assembly positions |
| glTF | `.gltf`, `.glb` | The shape. A `.gltf` needs its `.bin` files beside it |
| OBJ | `.obj` | The shape |
| PLY | `.ply`, binary or text | The shape |
| G-code | `.gcode`, `.gco`, `.bgcode` | The picture your slicer saved in the file, with slicer, print time, filament and layer height. A file without a picture shows its first lines |

Drag to turn a model, scroll or press + and - to zoom, press W for wireframe and R to start over. Press Space or Escape to close.

![A gear shown as a wireframe](images/wireframe.png)

![A G-code file: the slicer's picture with print time and filament below](images/gcode.png)

Limits:

- A model file may be up to 100 MB. STEP has no size limit, but gets 90 seconds and 4 GB of memory.
- A model may have 1.5 million triangles. STL, 3MF and glTF files with more show their details only. OBJ, PLY and STEP files show the part that was read, with a note saying it is partial.
- OBJ and PLY files do not say which way is up. One exported with Z up lies on its side until you turn it.

## Images

| Format | Extensions |
|---|---|
| Common images | `.png`, `.jpg`, `.webp`, `.gif`, `.bmp`, `.tif`, `.ico`, `.tga` |
| Animations | `.gif`, animated `.webp`, animated `.png` (APNG) |
| HEIC and AVIF | `.heic`, `.heif`, `.avif` |
| JPEG XL | `.jxl` |
| SVG | `.svg`, `.svgz` |
| Camera RAW | `.cr2`, `.cr3`, `.nef`, `.nrw`, `.arw`, `.sr2`, `.srf`, `.orf`, `.rw2`, `.raf`, `.dng`, `.pef`, `.srw` |
| HDR and Netpbm | `.hdr`, `.pbm`, `.pgm`, `.ppm` |

Use + and - to zoom and F to fit the window. Animations play with their own timing and cannot be zoomed.

An SVG is redrawn sharp at every zoom. Pictures it links to on disk or on the web are not loaded.

A RAW file shows the JPEG the camera stored inside it, turned upright. A RAW file without one shows its details only.

## Documents, tables and text

Scroll long files with the mouse or touchpad; Up and Down go to the next file.

| Format | Extensions | What you see |
|---|---|---|
| PDF | `.pdf` | Pages |
| Markdown | `.md`, `.markdown` | Headings, lists, quotes, code and tables |
| Source code and settings files | Rust, C, Python, JavaScript, shell, TOML, YAML, JSON and many more | Colored by language, following the light or dark theme |
| Other text | `.txt`, logs, files with no extension that hold text | Plain text |
| Tables | `.csv`, `.tsv` | Columns. The separator may be a comma, tab, semicolon or pipe |
| Spreadsheets | `.xlsx`, `.xlsm`, `.xls`, `.ods` | One sheet at a time, with tabs. Formulas show the last value saved |
| Word processing | `.docx`, `.doc`, `.odt`, `.rtf` | Pages, with LibreOffice |
| Presentations | `.pptx`, `.ppt`, `.odp` | Slides, with LibreOffice |

In a PDF or a converted document, `,` and `.` turn the page, + and - zoom, and F switches between the whole page and the full width. R returns to the fit. In a spreadsheet, `,` and `.` change sheets. In Markdown, M switches between the formatted text and the source.

![A spreadsheet with a tab for each sheet](images/spreadsheet.png)

**LibreOffice** is needed to show word-processor files and presentations as they print. Previewer runs it in the background with macros off, for at most 30 seconds, and keeps the result so the same file opens faster next time. Without LibreOffice you get:

- `.docx`: the text, with headings, lists and tables.
- `.pptx`: the picture stored in the file, or the text of each slide.
- `.odt` and `.odp`: the picture stored in the file, if there is one.
- `.doc`, `.ppt` and `.rtf`: the file's details.

Spreadsheets do not need it.

Long files are cut short: 256 kB of text, 200 rows and 40 columns of a table or sheet, and 32 sheets of a spreadsheet. A text file over 8 MB shows its details only.

## Video, audio and fonts

| Format | Extensions | What you see |
|---|---|---|
| Video | `.mp4`, `.webm`, `.mkv`, `.mov`, `.avi` and others | The video, playing |
| Audio | `.mp3`, `.ogg`, `.opus`, `.flac`, `.wav`, `.m4a` and others | Cover art and tags, playing |
| Fonts | `.ttf`, `.otf`, `.ttc`, `.woff`, `.woff2` | Sample text in the font |

Playback starts at once. P pauses, and Left and Right jump 5 seconds. There is no volume control; use the desktop's.

Video and audio are decoded by GStreamer, so what plays depends on the plugins installed. The `.deb` brings the base and good sets. For H.264, H.265 or AAC, install `gstreamer1.0-libav`.

## Archives and everything else

ZIP, 7-Zip and tar files (`.tar`, `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tar.zst`) show a list of what is inside: name, size and date, with a total. Nothing is unpacked to disk. The list stops at 1000 entries.

Any other file shows its name, type, size, date and path.

Macros in a file do not run, and nothing the file links to on the web is fetched.

## Thumbnails

The `.deb` adds a thumbnailer, a small entry that tells file managers to ask Previewer for pictures. COSMIC Files uses it, and so do GNOME Files, Nemo, Caja and Thunar with Tumbler. KDE Dolphin does not.

![COSMIC Files with thumbnails for G-code, STL, 3MF and spreadsheet files](images/cosmic-files.png)

| Files | Thumbnail |
|---|---|
| STL, 3MF, STEP, glTF, OBJ, PLY | The model |
| G-code | The slicer's picture, if the file has one |
| WOFF2 fonts | "Aa" in the font |
| HEIC, AVIF, JPEG XL, camera RAW | The photo |
| `.docx`, `.pptx`, `.odt`, `.odp` | The picture stored in the file, if there is one |
| `.xlsx`, `.xlsm`, `.ods` | The stored picture, or the first rows |

Other types keep the thumbnails your system already makes.

A file manager makes a thumbnail the first time you see a file and keeps it in `~/.cache/thumbnails/`. It also remembers failures, in `~/.cache/thumbnails/fail/`. A thumbnail that takes over 5 seconds (8 for STEP) is given up.

After installing, close every COSMIC Files window and open it again. To retry files that failed earlier:

```sh
rm -r ~/.cache/thumbnails/fail
```

**Turning them off.** There is no switch in Previewer. This moves the thumbnailer entry aside, and it stays aside through upgrades:

```sh
sudo dpkg-divert --local --rename \
  --divert /usr/share/doc/cosmic-ext-previewer/thumbnailer.off \
  --add /usr/share/thumbnailers/io.github.prestonbrown.cosmic-ext-previewer.thumbnailer
```

To turn them back on:

```sh
sudo dpkg-divert --rename \
  --remove /usr/share/thumbnailers/io.github.prestonbrown.cosmic-ext-previewer.thumbnailer
```

Restart the file manager after either. Thumbnails already made stay in the cache.

## Settings

Previewer has no settings. It follows the desktop's theme, and the only choice it saves is the quick preview key, which lives in COSMIC's shortcuts.

## Keyboard reference

| Key | Does |
|---|---|
| Space, Escape | Close. Escape first closes an open menu or side page, or leaves full screen |
| Ctrl+=, Ctrl+- | Make the window bigger or smaller |
| Ctrl+0 | Back to the file's own size |
| Ctrl+O | Open a file |
| Ctrl+? | Keyboard shortcuts (not in the floating preview) |
| F11 | Fill the screen (floating preview only) |
| Up, Down | Previous or next file |
| Page Up, Page Down | Five files back or ahead |
| + and - | Zoom |
| F | Fit an image to the window; switch a page between whole and full width |
| R | Reset the view |
| W | Wireframe on or off |
| M | Markdown formatted or as source |
| , and . | Previous or next page, slide or sheet |
| P | Play or pause |
| Left, Right | Back or ahead 5 seconds |

## Command line

| Command | Does |
|---|---|
| `cosmic-ext-previewer` | The window that offers to open a file |
| `cosmic-ext-previewer FILE` | Preview a file |
| `cosmic-ext-previewer --install-shortcut [KEY]` | Bind KEY, or Alt+Space, to quick preview |
| `cosmic-ext-previewer --remove-shortcut` | Remove that shortcut |
| `cosmic-ext-previewer --quick-preview` | Preview the file selected in COSMIC Files; the shortcut runs this |
| `cosmic-ext-previewer --thumbnail IN OUT SIZE` | Write a PNG thumbnail of IN to OUT |
| `cosmic-ext-previewer --dbus-service` | Wait for other programs to ask for a preview; D-Bus starts this |
| `cosmic-ext-previewer --help` | Show the usage |

Programs that want to show previews can use the [D-Bus interface](DEVELOPING.md#d-bus-interface).

## The .deb, Flatpak and AppImage

| | .deb | Flatpak | AppImage |
|---|---|---|---|
| Every file type above | Yes | Yes | Yes |
| Pages for office files (LibreOffice) | Yes | No | Yes, with LibreOffice installed |
| Open With entry | Yes | Yes | Only if you add one |
| Thumbnails | Yes | No | No |
| Quick preview with Alt+Space | Yes | No | No |
| Floating preview | Yes | No | No |

**Flatpak.** Run it with:

```sh
flatpak run io.github.prestonbrown.cosmic-ext-previewer <file>
```

The [preview key for other desktops](#a-preview-key-on-other-desktops) works with it. It can read your files but not change them. It cannot see the computer's `/tmp`. It cannot run LibreOffice, so word-processor files and presentations show what is listed above under "Without LibreOffice".

**AppImage.** It carries its own GStreamer and HEIC plugins. Do not use `--install-shortcut` from it: the shortcut would point to a temporary folder that goes away when the AppImage closes.

## Troubleshooting

**A window shows only name, type, size and path.** Previewer has no viewer for that type. A line at the top says what is wrong, when something is.

**"File not found".** The path does not exist, or the Flatpak cannot see it.

**"Install LibreOffice for a full preview".** Install `libreoffice-writer` and `libreoffice-impress`.

**"LibreOffice could not convert this file".** The rest of the line says why, for example that it took longer than 30 s. The built-in view stays.

**A video or song will not play.** The reason in the window usually names what is missing. Install `gstreamer1.0-libav` or the plugin it names.

**"Too deeply nested to render; showing the text."** A Markdown file with very deep lists or quotes is shown as its source.

**"Listing incomplete".** An archive was damaged or too large to read in full.

**Alt+Space does nothing.** It works with COSMIC Files focused and a file selected, on the COSMIC desktop, with the `.deb`. Check that nothing else holds the key. To see each step, run the command with a delay, then click COSMIC Files and select a file:

```sh
sleep 5; COSMIC_EXT_PREVIEWER_TRACE=1 cosmic-ext-previewer --quick-preview
```

**The key does nothing on GNOME, KDE Plasma, Cinnamon or Xfce.** Alt+Space and `--install-shortcut` are for COSMIC. See [A preview key on other desktops](#a-preview-key-on-other-desktops).

**"… is used by …" or "… is already bound to …".** Pick another key, such as one the message suggests.

**No thumbnails.** Close every COSMIC Files window, clear `~/.cache/thumbnails/fail`, and open the folder again. Only the `.deb` adds thumbnails.

**The floating preview gets in the way.** Run with `COSMIC_EXT_PREVIEWER_OVERLAY=0` in the environment to get an ordinary window.

To report a problem, [open an issue](https://github.com/prestonbrown/cosmic-ext-previewer/issues) and attach a sample file if you can.
