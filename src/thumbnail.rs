// SPDX-License-Identifier: GPL-3.0-only

//! `--thumbnail <input> <output.png> <size>`: the freedesktop thumbnailer
//! entry point. File managers call it once per file in a folder, so it draws
//! one still image with no window, no D-Bus and no GPU, under a wall-clock
//! limit, and leaves no output behind when it fails.

use crate::viewers::gcode;
use crate::viewers::load::CancelToken;
use crate::viewers::mesh::{self, loader, raster, threemf_loader};
use crate::viewers::{jxl, office, raw};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

/// Wall-clock limit for one thumbnail.
pub const TIME_LIMIT: Duration = Duration::from_secs(5);
/// STEP is allowed longer: the OpenCASCADE helper has to start, parse and
/// tessellate.
pub const STEP_TIME_LIMIT: Duration = Duration::from_secs(8);
/// Overrides both limits, in milliseconds. Meant for tests.
pub const TIME_LIMIT_ENV: &str = "COSMIC_EXT_PREVIEWER_THUMBNAIL_TIMEOUT_MS";
/// How long a cancelled job may take to stop (a STEP helper is killed within
/// 200 ms) before the process gives up on it and exits.
const CANCEL_GRACE: Duration = Duration::from_millis(1500);

/// Largest and smallest side a request is honoured at.
const MAX_SIDE: u32 = 2048;
const MIN_SIDE: u32 = 8;
/// Largest HEIC file read.
const MAX_HEIC_BYTES: u64 = 100 * 1000 * 1000;

/// MIME types a thumbnailer keyfile for this mode lists. The keyfile in
/// `res/` carries the same set.
pub const MIME_TYPES: &[&str] = &[
    "model/stl",
    "model/x.stl-binary",
    "model/x.stl-ascii",
    "application/vnd.ms-pki.stl",
    "model/step",
    "application/step",
    "application/x-step",
    "model/gltf+json",
    "model/gltf-binary",
    "model/3mf",
    "application/vnd.ms-3mfdocument",
    "model/obj",
    "model/x.ply",
    "text/x.gcode",
    "application/x-bgcode",
    "font/woff2",
    "image/heif",
    "image/heic",
    "image/heif-sequence",
    "image/heic-sequence",
    "image/avif",
    "image/avif-sequence",
    "image/jxl",
    "image/x-canon-cr2",
    "image/x-canon-cr3",
    "image/x-nikon-nef",
    "image/x-nikon-nrw",
    "image/x-sony-arw",
    "image/x-sony-sr2",
    "image/x-sony-srf",
    "image/x-olympus-orf",
    "image/x-panasonic-rw2",
    "image/x-panasonic-raw",
    "image/x-fuji-raf",
    "image/x-adobe-dng",
    "image/x-pentax-pef",
    "image/x-samsung-srw",
    "application/vnd.oasis.opendocument.text",
    "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.presentation",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.ms-excel.sheet.macroEnabled.12",
];

/// What a thumbnail is drawn from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Mesh,
    /// The picture a G-code file carries.
    Gcode,
    Woff2,
    Heif,
    /// The JPEG preview inside a camera RAW file.
    Raw,
    Jxl,
    /// The picture an office file carries, or a spreadsheet's first rows.
    Office(office::Kind),
}

/// The renderer for a listed MIME type.
pub fn kind_for_mime(mime: &str) -> Option<Kind> {
    match mime {
        "font/woff2" => Some(Kind::Woff2),
        m if gcode::MIMES.contains(&m) => Some(Kind::Gcode),
        "image/heif"
        | "image/heic"
        | "image/heif-sequence"
        | "image/heic-sequence"
        | "image/avif"
        | "image/avif-sequence" => Some(Kind::Heif),
        "image/jxl" => Some(Kind::Jxl),
        m if raw::MIME_TYPES.contains(&m) => Some(Kind::Raw),
        m if loader::claimed_by(m, Path::new("")).is_some() => Some(Kind::Mesh),
        m => office::Kind::from_mime(m)
            .filter(|k| office::thumb::handles(*k))
            .map(Kind::Office),
    }
}

/// The renderer for a file, from its content first and its name second.
/// Anything else goes to the mesh loaders, which fail on what they cannot read.
fn kind_for_file(path: &Path) -> Kind {
    let mut head = [0u8; 16];
    let n = std::fs::File::open(path)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
        .unwrap_or(0);
    let head = &head[..n];
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let heif_brand = head.len() >= 12
        && &head[4..8] == b"ftyp"
        && [
            b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"mif1", b"msf1", b"avif",
            b"avis",
        ]
        .iter()
        .any(|b| &head[8..12] == *b);
    if head.starts_with(b"GCDE") || gcode::is_gcode_path(path) {
        Kind::Gcode
    } else if head.starts_with(b"wOF2") || ext == "woff2" {
        Kind::Woff2
    } else if heif_brand || matches!(ext.as_str(), "heic" | "heif" | "avif") {
        Kind::Heif
    } else if jxl::is_jxl("", path) || head.starts_with(&[0xff, 0x0a]) {
        Kind::Jxl
    } else if raw::is_raw("", path) {
        Kind::Raw
    } else if let Some(kind) = office::Kind::from_extension(&ext) {
        Kind::Office(kind)
    } else {
        Kind::Mesh
    }
}

/// A `file://` URI as a path, or the argument unchanged when it is one
/// already. Files passes `%u` as the plain path; other callers pass a URI.
pub fn input_path(arg: &str) -> PathBuf {
    let Some(rest) = arg.strip_prefix("file://") else {
        return PathBuf::from(arg);
    };
    // `file://host/path`: the host is ignored, the path starts at the slash.
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).and_then(|&b| hex(b)),
                bytes.get(i + 2).and_then(|&b| hex(b)),
            )
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    PathBuf::from(std::ffi::OsString::from(
        String::from_utf8_lossy(&out).into_owned(),
    ))
}

/// Pixels of a finished thumbnail, at most the requested side each way.
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Draws the thumbnail of `path` at most `size` pixels per side, stopping
/// early once `cancel` is set.
pub fn render(path: &Path, size: u32, cancel: &CancelToken) -> Result<Thumb, String> {
    let size = size.clamp(MIN_SIDE, MAX_SIDE);
    match kind_for_file(path) {
        Kind::Mesh => render_mesh(path, size, cancel),
        Kind::Gcode => render_gcode(path, size, cancel),
        Kind::Woff2 => render_font(path, size),
        Kind::Heif => render_heif(path, size),
        Kind::Raw => render_still(raw::load(path)?, size),
        Kind::Jxl => render_still(jxl::load(path)?, size),
        Kind::Office(kind) => render_still(
            image::DynamicImage::ImageRgba8(office::thumb::render(
                path, kind, size, cancel, TIME_LIMIT,
            )?),
            size,
        ),
    }
}

fn render_gcode(path: &Path, size: u32, cancel: &CancelToken) -> Result<Thumb, String> {
    let img = gcode::thumbnail_picture(path, cancel)?;
    let rgba = img.thumbnail(size, size).to_rgba8();
    Ok(Thumb {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

fn render_mesh(path: &Path, size: u32, cancel: &CancelToken) -> Result<Thumb, String> {
    let loaded = match loader::load_for_thumbnail(path, cancel) {
        Ok(l) => l,
        Err(reason) => {
            let img = threemf_loader::picture_for(path).map_err(|_| reason)?;
            let rgba = img.thumbnail(size, size).to_rgba8();
            return Ok(Thumb {
                width: rgba.width(),
                height: rgba.height(),
                rgba: rgba.into_raw(),
            });
        }
    };
    if cancel.is_cancelled() {
        return Err("cancelled".to_string());
    }
    let norm = loaded.mesh.normalized();
    let camera = mesh::fit_camera(&norm);
    let side = size as f32;
    let (width, height, rgba) = raster::render_mesh(&norm, &camera, (side, side), false);
    Ok(Thumb {
        width,
        height,
        rgba,
    })
}

/// Page colour behind a specimen and the ink on it.
const FONT_PAPER: [u8; 4] = [0xf6, 0xf6, 0xf4, 0xff];
const FONT_INK: [u8; 3] = [0x20, 0x20, 0x20];
/// Share of the side the sample fills.
const FONT_FILL: f32 = 0.78;

fn render_font(path: &Path, size: u32) -> Result<Thumb, String> {
    use ab_glyph::FontRef;
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > crate::viewers::webfont::MAX_SFNT_BYTES as u64 {
        return Err("font file too large".to_string());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let sfnt = if crate::viewers::webfont::is_webfont(&bytes) {
        crate::viewers::webfont::to_sfnt(&bytes)?
    } else {
        bytes
    };
    let font = FontRef::try_from_slice(&sfnt).map_err(|e| e.to_string())?;
    let target = size as f32 * FONT_FILL;
    let mut em = size as f32 * 0.55;
    let mut cov = None;
    // A second pass rescales the em so the sample's ink, not its metrics,
    // fills the canvas.
    for _ in 0..2 {
        let c = crate::viewers::specimen::rasterize(&font, "Aa", em, f32::MAX)?;
        let Some((x0, y0, x1, y1)) = c.ink_bounds() else {
            return Err("font has no drawable sample".to_string());
        };
        let longest = ((x1 - x0).max(y1 - y0)) as f32;
        if (longest - target).abs() <= 1.0 {
            cov = Some(c);
            break;
        }
        em = (em * target / longest).clamp(4.0, size as f32 * 4.0);
        cov = Some(c);
    }
    let cov = cov.ok_or("font has no drawable sample")?;
    let (x0, y0, x1, y1) = cov.ink_bounds().ok_or("font has no drawable sample")?;
    let (iw, ih) = (x1 - x0, y1 - y0);
    let (ox, oy) = (
        (size.saturating_sub(iw) / 2) as i64 - x0 as i64,
        (size.saturating_sub(ih) / 2) as i64 - y0 as i64,
    );
    let mut rgba = vec![0u8; size as usize * size as usize * 4];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&FONT_PAPER);
    }
    for y in y0..y1 {
        for x in x0..x1 {
            let (dx, dy) = (x as i64 + ox, y as i64 + oy);
            if dx < 0 || dy < 0 || dx >= size as i64 || dy >= size as i64 {
                continue;
            }
            let a = u32::from(cov.alpha[(y * cov.width + x) as usize]);
            let at = (dy as usize * size as usize + dx as usize) * 4;
            for c in 0..3 {
                let paper = u32::from(FONT_PAPER[c]);
                rgba[at + c] = ((u32::from(FONT_INK[c]) * a + paper * (255 - a)) / 255) as u8;
            }
        }
    }
    Ok(Thumb {
        width: size,
        height: size,
        rgba,
    })
}

fn render_still(img: image::DynamicImage, size: u32) -> Result<Thumb, String> {
    let small = img.thumbnail(size, size).to_rgba8();
    Ok(Thumb {
        width: small.width(),
        height: small.height(),
        rgba: small.into_raw(),
    })
}

#[cfg(feature = "heic")]
fn render_heif(path: &Path, size: u32) -> Result<Thumb, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_HEIC_BYTES {
        return Err("file too large".to_string());
    }
    let (img, _) = crate::viewers::image::decode_heic(path)?;
    let small = img.thumbnail(size, size).to_rgba8();
    Ok(Thumb {
        width: small.width(),
        height: small.height(),
        rgba: small.into_raw(),
    })
}

#[cfg(not(feature = "heic"))]
fn render_heif(_path: &Path, _size: u32) -> Result<Thumb, String> {
    let _ = MAX_HEIC_BYTES;
    Err("built without HEIC support".to_string())
}

/// Time limit for `path`: STEP gets longer, the environment overrides both.
fn time_limit(path: &Path) -> Duration {
    if let Some(ms) = std::env::var(TIME_LIMIT_ENV)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        return Duration::from_millis(ms);
    }
    let step = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("step") || e.eq_ignore_ascii_case("stp"));
    if step { STEP_TIME_LIMIT } else { TIME_LIMIT }
}

/// Runs `job` on its own thread and waits at most `limit`. At the limit the
/// job's cancel token is set and it gets `CANCEL_GRACE` to stop; a job that
/// does not (a parser with no cancel points) is abandoned, to die with the
/// process.
pub fn run_with_limit<T: Send + 'static>(
    limit: Duration,
    job: impl FnOnce(CancelToken) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let cancel = CancelToken::default();
    let (tx, rx) = mpsc::channel();
    let token = cancel.clone();
    std::thread::spawn(move || {
        let _ = tx.send(job(token));
    });
    match rx.recv_timeout(limit) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            cancel.cancel();
            // A result that arrives during the grace period is late: the
            // limit was the contract.
            let _ = rx.recv_timeout(CANCEL_GRACE);
            Err("time limit exceeded".to_string())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err("renderer panicked".to_string()),
    }
}

/// Renders `input` to a PNG at `output`. Nothing is written on failure.
pub fn thumbnail(input: &Path, output: &Path, size: u32, limit: Duration) -> Result<(), String> {
    let path = input.to_path_buf();
    let thumb = run_with_limit(limit, move |cancel| render(&path, size, &cancel))?;
    let img = image::RgbaImage::from_raw(thumb.width, thumb.height, thumb.rgba)
        .ok_or("renderer returned a short buffer")?;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    std::fs::write(output, png).map_err(|e| {
        let _ = std::fs::remove_file(output);
        e.to_string()
    })
}

/// Entry point for `--thumbnail`: the process exit code.
pub fn run(input: &str, output: &Path, size: u32) -> i32 {
    let path = input_path(input);
    match thumbnail(&path, output, size, time_limit(&path)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("cosmic-ext-previewer: thumbnail of {}: {e}", path.display());
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    #[test]
    fn plain_paths_pass_through_and_uris_are_decoded() {
        assert_eq!(input_path("/a/b c.stl"), PathBuf::from("/a/b c.stl"));
        assert_eq!(
            input_path("file:///a/b%20c%25.stl"),
            PathBuf::from("/a/b c%.stl")
        );
        assert_eq!(input_path("file://host/a/b.stl"), PathBuf::from("/a/b.stl"));
        assert_eq!(
            input_path("file:///a/100%.stl"),
            PathBuf::from("/a/100%.stl")
        );
    }

    #[test]
    fn a_job_that_ignores_cancel_is_abandoned_at_limit_plus_grace() {
        let start = Instant::now();
        let r: Result<(), String> = run_with_limit(Duration::from_millis(50), |_| {
            std::thread::sleep(Duration::from_secs(30));
            Ok(())
        });
        assert!(r.is_err());
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_job_that_honours_cancel_is_told_at_the_limit() {
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        let start = Instant::now();
        let r: Result<(), String> = run_with_limit(Duration::from_millis(50), move |cancel| {
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            flag.store(true, Ordering::SeqCst);
            Ok(())
        });
        assert!(r.is_err(), "a result after the limit is late");
        assert!(stopped.load(Ordering::SeqCst));
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn a_fast_job_returns_its_result() {
        assert_eq!(run_with_limit(Duration::from_secs(1), |_| Ok(7)), Ok(7));
    }

    #[test]
    fn a_panicking_job_is_an_error() {
        let r: Result<(), String> = run_with_limit(Duration::from_secs(1), |_| panic!("boom"));
        assert!(r.is_err());
    }

    #[test]
    fn step_files_get_the_longer_limit() {
        assert!(time_limit(Path::new("/x/a.STEP")) > time_limit(Path::new("/x/a.stl")));
        assert_eq!(time_limit(Path::new("/x/a.stp")), STEP_TIME_LIMIT);
    }
}
