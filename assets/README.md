# Test fixtures

| File | Provenance | License |
|------|------------|---------|
| `test-font.ttf` | Copy of `LiberationSans-Regular.ttf` from the `fonts-liberation` system package (`/usr/share/fonts/truetype/liberation/`) | SIL Open Font License 1.1 — freely redistributable |
| `test-font-mono.ttf` | Copy of `LiberationMono-Regular.ttf` from the same `fonts-liberation` package | SIL Open Font License 1.1 — freely redistributable |
| `test.heic` | Generated locally during development (tiny AV1-in-HEIF still image, ~1.6 KB) | Original work of this repo (GPL-3.0-only) |
| `test.avif` | `convert rose: test.avif` (ImageMagick 6.9.12 with libheif 1.17.6; 70x46, ~1 KB) | Original work of this repo (GPL-3.0-only) |
| `test.jxl` | `ffmpeg -f lavfi -i testsrc2=size=96x64 -frames:v 1 test.jxl` (libjxl encoder; 96x64, ~2.5 KB) | Original work of this repo (GPL-3.0-only) |
| `test-anim.webp`, `test-anim.apng` | Three 32x24 frames (red, green, blue, 100 ms each, looping) from `ffmpeg -f lavfi color=...` with the `libwebp_anim` / `apng` muxers; the WebP frame durations (written as 0) patched to 100 ms | Original work of this repo (GPL-3.0-only) |
| `test-video.webm` | `gst-launch-1.0 videotestsrc pattern=smpte` (320x180, 2 s, VP8) | Original work of this repo (GPL-3.0-only) |
| `test-audio.ogg` | `audiotestsrc` 440 Hz, 2 s, Vorbis, tags title/artist/album, no cover art | Original work of this repo (GPL-3.0-only) |
| `test-audio-art.mp3` | `audiotestsrc` 440 Hz, 2 s, MP3, ID3v2 tags plus an embedded 200x200 JPEG cover (`videotestsrc pattern=ball`) | Original work of this repo (GPL-3.0-only) |
| `test-font-subset.ttf` | `test-font.ttf` subset to printable ASCII with fontTools (hinting dropped, left-side bearings set to glyph xMin) | SIL OFL 1.1 |
| `test-font-mono-subset.ttf` | `JetBrainsMono-Regular.ttf` (fonts-jetbrains-mono) subset to printable ASCII with fontTools; a visibly different face for the specimen-rendering tests | SIL OFL 1.1 |
| `test-font-subset.woff`, `.woff2`, `.hmtx.woff2` | `test-font-subset.ttf` through fontTools (`ttLib.woff2.compress`; the `.hmtx.woff2` also transforms `hmtx`) | SIL OFL 1.1 |
| `hostile-brotli-bomb.woff2` | Header and table directory of `test-font-subset.woff2` with the Brotli stream swapped for 200 MiB of zeros (317 bytes) | Original work of this repo (GPL-3.0-only) |

The fixtures are committed so the font and HEIC viewer tests exercise real files on
any checkout. If a fixture is missing the tests fail loudly (see
`src/viewers/font.rs` and `src/viewers/image.rs`).
