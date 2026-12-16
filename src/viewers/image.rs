use crate::registry::{Rank, Viewer};
use image::DynamicImage;
use mime::Mime;
use std::path::Path;

pub struct ImageViewer;

impl Viewer for ImageViewer {
    fn id(&self) -> &'static str {
        "image"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        // HEIC/HEIF decode needs system libheif (`heic` feature); claim
        // those essences explicitly only when it is available.
        #[cfg(feature = "heic")]
        if is_heif_family(mime) {
            return Rank::Preferred;
        }
        if mime.type_() == mime::IMAGE || super::jxl::is_jxl(mime.essence_str(), path) {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

/// HEIC, HEIF and AVIF share libheif's container; AVIF needs an AV1 decoder
/// plugin next to it (`libheif-plugin-aomdec` or `-dav1d`).
pub fn is_heif_family(mime: &Mime) -> bool {
    matches!(
        mime.essence_str(),
        "image/heic" | "image/heif" | "image/avif"
    )
}

#[derive(Clone, Copy, Debug)]
pub struct Dimensions {
    pub width: u32,
    pub height: u32,
}

pub const DECODE_ASYNC_ABOVE: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub enum Zoom {
    Fit,
    Factor(f32),
}

pub fn clamp_factor(f: f32) -> f32 {
    f.clamp(0.05, 20.0)
}

pub fn fitted_factor(img: Dimensions, viewport: (f32, f32)) -> f32 {
    let sx = viewport.0 / img.width as f32;
    let sy = viewport.1 / img.height as f32;
    clamp_factor(sx.min(sy).min(1.0))
}

/// Layout decision for a zoomed image: content smaller than the viewport in
/// both axes must be centered (no scrollable — iced anchors undersized
/// scrollable content at the top-left otherwise); larger content scrolls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomLayout {
    Centered,
    Scrollable,
}

pub fn zoom_layout(dims: Dimensions, factor: f32, viewport: (f32, f32)) -> ZoomLayout {
    let w = dims.width as f32 * factor;
    let h = dims.height as f32 * factor;
    if w <= viewport.0 && h <= viewport.1 {
        ZoomLayout::Centered
    } else {
        ZoomLayout::Scrollable
    }
}

#[derive(Clone, Debug)]
pub struct State {
    pub handle: cosmic::widget::image::Handle,
    pub dims: Dimensions,
    pub zoom: Zoom,
}

pub fn decode(path: &Path) -> Result<(DynamicImage, Dimensions), String> {
    // Sniff the format from content: the extension may lie.
    let img = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    let dims = Dimensions {
        width: img.width(),
        height: img.height(),
    };
    Ok((img, dims))
}

/// A raster file's size from its header, without decoding it; `None` for
/// formats the `image` crate cannot read.
pub fn header_dimensions(path: &Path) -> Option<Dimensions> {
    let (width, height) = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    Some(Dimensions { width, height })
}

/// Whether a file's header gives the size of the picture the `viewer`
/// shows. An image's does. A camera RAW's describes a thumbnail or an
/// unrotated preview, not the upright preview shown, and a drawing has no
/// raster header.
pub fn header_promises_shown_size(viewer: &str) -> bool {
    viewer == "image"
}

pub fn to_handle(img: &DynamicImage) -> cosmic::widget::image::Handle {
    let rgba = img.to_rgba8();
    cosmic::widget::image::Handle::from_rgba(rgba.width(), rgba.height(), rgba.into_raw())
}

/// Decode a HEIC/HEIF/AVIF file via system libheif into RGBA.
///
/// libheif-rs 2.x API: `LibHeif` is the init guard, `HeifContext` reads the
/// file, and decoding lives on the guard (`lib_heif.decode`), which also
/// applies the file's rotation/crop/mirror transforms.
#[cfg(feature = "heic")]
pub fn decode_heic(path: &Path) -> Result<(DynamicImage, Dimensions), String> {
    use libheif_rs::{ColorSpace, LibHeif, RgbChroma};

    let lib_heif = LibHeif::new();
    // libheif-rs 2.x takes the file name as UTF-8 `&str`, not a path.
    let name = path
        .to_str()
        .ok_or_else(|| "heic: non-UTF-8 path".to_string())?;
    let ctx = libheif_rs::HeifContext::read_from_file(name).map_err(|e| e.to_string())?;
    let handle = ctx.primary_image_handle().map_err(|e| e.to_string())?;
    let decoded = lib_heif
        .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), None)
        .map_err(|e| e.to_string())?;

    let planes = decoded.planes();
    let plane = planes
        .interleaved
        .ok_or_else(|| "heic: missing interleaved plane".to_string())?;
    let (w, h) = (plane.width, plane.height);
    let (row, stride) = (w as usize * 4, plane.stride);
    if w == 0 || h == 0 || stride < row || plane.data.len() < stride * h as usize {
        return Err(format!("heic: bad plane {w}x{h} (stride {stride})"));
    }
    let mut rgba = Vec::with_capacity(row * h as usize);
    for y in 0..h as usize {
        rgba.extend_from_slice(&plane.data[y * stride..y * stride + row]);
    }
    let buf = image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| "heic: buffer size mismatch".to_string())?;
    let dims = Dimensions {
        width: w,
        height: h,
    };
    Ok((DynamicImage::ImageRgba8(buf), dims))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_images_header_gives_the_size_shown() {
        assert!(header_promises_shown_size("image"));
        assert!(!header_promises_shown_size("raw"));
        assert!(!header_promises_shown_size("svg"));
    }

    #[test]
    fn decodes_generated_png() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let p = dir.join("t.png");
        let img = image::DynamicImage::new_rgba8(3, 2);
        img.save_with_format(&p, image::ImageFormat::Png).unwrap();
        let (decoded, dims) = decode(&p).unwrap();
        assert_eq!((dims.width, dims.height), (3, 2));
        assert_eq!(decoded.width(), 3);
    }

    #[test]
    fn clamp_factor_bounds() {
        assert_eq!(clamp_factor(0.001), 0.05);
        assert_eq!(clamp_factor(99.0), 20.0);
        assert_eq!(clamp_factor(1.0), 1.0);
    }

    #[test]
    fn fitted_factor_scales_down() {
        let img = Dimensions {
            width: 2000,
            height: 1000,
        };
        assert!((fitted_factor(img, (1000.0, 1000.0)) - 0.5).abs() < 1e-6);
        let small = Dimensions {
            width: 10,
            height: 10,
        };
        assert!((fitted_factor(small, (1000.0, 1000.0)) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn zoom_layout_centers_when_smaller_than_viewport() {
        let img = Dimensions {
            width: 100,
            height: 50,
        };
        assert_eq!(zoom_layout(img, 1.0, (480.0, 600.0)), ZoomLayout::Centered);
        // Just under filling one axis is still centered-able (nothing to scroll)
        assert_eq!(zoom_layout(img, 4.79, (480.0, 600.0)), ZoomLayout::Centered);
    }

    #[test]
    fn zoom_layout_scrolls_when_larger_than_viewport() {
        let img = Dimensions {
            width: 100,
            height: 50,
        };
        assert_eq!(
            zoom_layout(img, 5.0, (480.0, 600.0)),
            ZoomLayout::Scrollable // 500 wide > 480
        );
        assert_eq!(
            zoom_layout(img, 12.1, (480.0, 600.0)),
            ZoomLayout::Scrollable // 605 tall > 600
        );
    }

    #[test]
    fn rejects_garbage() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let p = dir.join("garbage.png");
        std::fs::write(&p, b"not a png").unwrap();
        assert!(decode(&p).is_err());
    }
}

#[cfg(all(test, feature = "heic"))]
mod heic_tests {
    use super::*;

    #[test]
    fn decode_heic_fixture() {
        // Committed fixture (see assets/README.md for provenance). Fail
        // loudly if someone deletes it — HEIC decode needs a real file.
        let bytes = std::fs::read("assets/test.heic")
            .unwrap_or_else(|e| panic!("assets/test.heic missing ({e}); see assets/README.md"));
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let p = dir.join("test.heic");
        std::fs::write(&p, bytes).unwrap();
        let (img, dims) = decode_heic(&p).unwrap();
        assert!(dims.width > 0 && dims.height > 0);
        assert_eq!(img.width(), dims.width);
        assert_eq!(img.height(), dims.height);
    }

    #[test]
    fn decode_heic_rejects_garbage() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let p = dir.join("garbage.heic");
        std::fs::write(&p, b"not a heif container").unwrap();
        assert!(decode_heic(&p).is_err());
    }
}
