# Third-party components and licenses

cosmic-ext-previewer itself is GPL-3.0-only (`LICENSE`). This file lists what else is built
into or shipped with it. The Rust crates are listed one by one, with their license texts,
in `THIRD-PARTY-LICENSES.md` (regenerate with `scripts/gen-third-party.py`).

## Embedded in the binary

| Component | License | Where it comes from | How it is used |
|---|---|---|---|
| pdfium (`libpdfium.so`) | BSD-3-Clause, plus the licenses of the libraries inside it (below) | Prebuilt, pinned and sha256-checked, from [bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) (MIT), downloaded by `build.rs` | Embedded in the executable, unpacked to the user cache directory, bound at run time |
| OpenCASCADE Technology 7.8 | LGPL-2.1 with the Open CASCADE exception | Built from the `occt-sys` crate source, `step-occt` feature | Linked statically into the STEP helper, which is embedded in the executable and runs as a separate process |
| tridi-step 3.2.0 (`vendor/tridi-step`) | MIT OR Apache-2.0 | Vendored with local changes (see `vendor/tridi-step/README-VENDORED.md`) | STEP helper protocol and C++ helper source |
| iced_tiny_skia 0.14.0 (`vendor/iced_tiny_skia`) | MIT | Vendored from libcosmic's iced fork with one changed file | Software renderer |
| iced_winit 0.14.0 (`vendor/iced_winit`) | MIT | Vendored from libcosmic's iced fork with one changed function (see its `README.md`) | Windowing runtime |
| winit-wayland 0.31.0-beta.2 (`vendor/winit-wayland`) | Apache-2.0 | Vendored from pop-os/winit `cosmic-0.14` with its window sizing changed (see its `README.md`) | Wayland windowing backend |
| woff2 (Google) | MIT | Vendored inside the `woofwoof` crate | WOFF2 font decoding, with Rust `brotli` |
| syntect grammars and themes (`two-face`) | MIT or Apache-2.0 for the crates; the bundled Sublime Text syntax definitions and color schemes carry their own permissive licenses (see `THIRD-PARTY-LICENSES.md`) | crates.io | Syntax highlighting of source and config files |
| libcosmic, iced, cosmic-text, ab_glyph and the other Rust crates | Per crate, mostly MIT or Apache-2.0 | crates.io and git | Linked statically; see `THIRD-PARTY-LICENSES.md` |

Crates with a weak-copyleft license: `libcosmic` and its `cosmic-*` crates, and `option-ext`
(MPL-2.0, source is public at the locations in `Cargo.lock`). `configparser` is offered as
MIT OR LGPL-3.0-or-later and is used under MIT; `self_cell` is used under Apache-2.0.

### Libraries inside pdfium

The pdfium binary statically contains the following. Their license texts are in
`licenses/pdfium/`.

| Library | License file |
|---|---|
| PDFium | `pdfium.txt` (BSD-3-Clause) |
| pdfium-binaries build scripts | `pdfium-binaries-LICENSE` (MIT) |
| Abseil | `abseil.txt` (Apache-2.0) |
| AGG | `agg23.txt` |
| fast_float | `fast_float.txt` |
| FreeType | `freetype.txt` (used under the FreeType License) |
| ICU | `icu.txt` |
| Little CMS | `lcms.txt` (MIT) |
| libjpeg-turbo | `libjpeg_turbo.ijg`, `libjpeg_turbo.md` |
| OpenJPEG | `libopenjpeg.txt` (BSD-2-Clause) |
| libpng | `libpng.txt` |
| libtiff | `libtiff.txt` |
| LLVM libc | `llvm-libc.txt` (Apache-2.0 with LLVM exception) |
| simdutf | `simdutf.txt` |
| zlib | `zlib.txt` |

## Linked dynamically, not distributed with the program

These are installed separately by the system package manager. The `.deb` depends on them.

| Library | License |
|---|---|
| libheif | LGPL-3.0-or-later |
| GStreamer and its plugins | LGPL-2.1-or-later |
| libwayland-client, libxkbcommon | MIT |

## Test fixtures

The fonts in `assets/` (Liberation Sans, Liberation Mono, JetBrains Mono, and subsets of
them) are under the SIL Open Font License 1.1 (`licenses/OFL-1.1.txt`). They are used only
by the test suite and are not installed. Other fixtures are original to this repository.

## OpenCASCADE and the LGPL

OpenCASCADE Technology is licensed under the GNU LGPL version 2.1 with the Open CASCADE
exception 1.0. The license texts ship in the `occt-sys` crate (`OCCT/LICENSE_LGPL_21.txt`,
`OCCT/OCCT_LGPL_EXCEPTION.txt`); the LGPL text is repeated in `THIRD-PARTY-LICENSES.md`.

The exception reads in full:

> The object code (i.e. not a source) form of a "work that uses the Library" can incorporate
> material from a header file that is part of the Library. As a special exception to the GNU
> Lesser General Public License version 2.1, you may distribute such object code incorporating
> material from header files provided with the Open CASCADE Technology libraries (including
> code of CDL generic classes) under terms of your choice, provided that you give prominent
> notice in supporting documentation to this code that it makes use of or is based on
> facilities provided by the Open CASCADE Technology software.

**This program makes use of facilities provided by the Open CASCADE Technology software.**
The STEP helper (`vendor/tridi-step/helper`) is compiled against OpenCASCADE headers and
statically linked with its libraries.

The exception only relaxes the terms for material taken from OpenCASCADE's headers. It does
not exempt the statically linked libraries, so LGPL-2.1 section 6 applies to the helper, and
this is how it is met:

- **Terms of the combined work.** The helper and the program that embeds it are distributed
  under licenses (MIT/Apache-2.0 and GPL-3.0-only) that let users modify them and reverse
  engineer them for debugging, which section 6 requires.
- **Source of the library.** OpenCASCADE is built from the `occt-sys` 7.8.1 crate, pinned in
  `Cargo.lock`, which carries the complete OpenCASCADE source:
  <https://crates.io/crates/occt-sys/7.8.1>. Upstream is <https://dev.opencascade.org/>.
  Anyone who receives a binary of this program may have that source on request to the
  maintainers (see the project's GitHub page) for three years from the release.
- **Relinking.** The complete source of the program, the helper and the build scripts is
  public. A user can rebuild with a modified OpenCASCADE, either by replacing the `occt-sys`
  source or by pointing `OCCT_INCLUDE_DIR` and `OCCT_LIB_DIR` at their own build
  (see `vendor/tridi-step/build.rs`), and the program uses the rebuilt helper.
- **Notices.** This section, the LGPL text, and the exception are distributed with the
  program (`/usr/share/doc/cosmic-ext-previewer/` in the `.deb`).
