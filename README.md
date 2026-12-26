# Previewer

Previewer (`cosmic-ext-previewer`) shows you what a file is without opening the program that made it. It is made for the COSMIC™ desktop and the viewer also runs on other Linux desktops, on Wayland or X11.

![Six preview windows: a 3D model, a song with its cover, Markdown, a Word document, Python source and a spreadsheet](docs/images/viewers.png)

The [manual](docs/MANUAL.md) lists every file type and explains each task.

## What it does

- Opens 3D models (STL, 3MF, STEP, glTF, OBJ, PLY), G-code, images and camera RAW, PDF, office documents, Markdown, source code, tables, archive listings, video, audio and fonts.
- Sizes its window to the file, and steps through the other files in the folder with Up and Down.
- Adds file-manager thumbnails for 3D models, G-code, WOFF2 fonts, HEIC, AVIF, JPEG XL, camera RAW and office files (`.deb` only).
- Previews the file selected in COSMIC Files with Alt+Space, if you turn that on (`.deb` only, experimental).

It does not edit files.

## Install

Download a package from the [latest release](https://github.com/prestonbrown/cosmic-ext-previewer/releases/latest). The release also has `SHA256SUMS`.

On Ubuntu or Pop!_OS 24.04 or newer, or another distribution with libheif 1.17 or newer:

```sh
sudo apt install ./cosmic-ext-previewer_*_amd64.deb
```

On any distribution, as a Flatpak:

```sh
flatpak install --user ./cosmic-ext-previewer-*-x86_64.flatpak
```

Or as an AppImage, which needs glibc 2.39 or newer:

```sh
chmod +x cosmic-ext-previewer-*-x86_64.AppImage
./cosmic-ext-previewer-*-x86_64.AppImage file.stl
```

The Flatpak and the AppImage are viewers only: no thumbnails and no Alt+Space. [What differs](docs/MANUAL.md#the-deb-flatpak-and-appimage).

## Start

- Open Previewer from the app library, then choose a file or drop one on the window.
- In a file manager, right-click a file, choose Open With, then Previewer.
- In a terminal, run `cosmic-ext-previewer <file>`.
- For Alt+Space in COSMIC Files, switch on Quick preview in that window (or run `cosmic-ext-previewer --install-shortcut`).
- On GNOME, KDE Plasma, Cinnamon or Xfce, you can [set up a preview key](docs/MANUAL.md#a-preview-key-on-other-desktops) in the file manager.

Space or Escape closes the preview. Ctrl+O opens a file. Ctrl+? lists the keys.

## Where data is stored

| Where | What |
|---|---|
| `~/.cache/cosmic-ext-previewer/` | The screen size last seen, the unpacked PDF library, converted office documents (up to 256 MiB) and LibreOffice's own profile |
| `~/.cache/thumbnails/` | Thumbnails, written by your file manager |
| `~/.config/cosmic/com.system76.CosmicSettings.Shortcuts/v1/custom` | The quick preview shortcut, only if you turn it on |

There is no settings file.

## What it connects to

Nothing on the network. It uses the session D-Bus, so that other programs can ask it to show a file. Links in a previewed document are not followed. The Source code and Support links in About open in your browser when you click them.

## Known limits

- Models are gray: no textures, materials or animation, and no panning.
- RAW photos show the JPEG the camera stored; the sensor data is not developed.
- No RAR or password-protected archives, no EPUB or comics, no OpenEXR or DDS.
- Word-processor files and presentations need LibreOffice to look as they print.
- Quick preview works only from COSMIC Files (and from [Sextant](https://github.com/prestonbrown/cosmic-ext-sextant)), and it copies the selection through the clipboard.
- There are no Arm packages.

Missing a format? [Open an issue](https://github.com/prestonbrown/cosmic-ext-previewer/issues) with a sample file.

## Building

```sh
cargo build --release
```

This leaves out STEP, which needs `--features step-occt`. The packages needed, the build options and how to make the `.deb`, Flatpak and AppImage are in [docs/DEVELOPING.md](docs/DEVELOPING.md).

This project was written with substantial help from AI coding tools, and reviewed and tested by a human.

## License

GPL-3.0-only, see [LICENSE](LICENSE). Bundled third-party components and their licenses are listed in [THIRD-PARTY.md](THIRD-PARTY.md).

COSMIC is a trademark of System76, Inc. Previewer is an independent project and is not affiliated with or endorsed by System76.
