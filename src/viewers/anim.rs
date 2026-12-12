use image::AnimationDecoder;
use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct FrameTimeline {
    pub frames: Vec<cosmic::widget::image::Handle>,
    pub delays: Vec<Duration>,
}

impl FrameTimeline {
    pub fn advance(&self, idx: usize) -> (usize, Duration) {
        let next = (idx + 1) % self.frames.len();
        let delay = if self.delays[next].is_zero() {
            Duration::from_millis(100)
        } else {
            self.delays[next]
        };
        (next, delay)
    }
}

/// Frames kept for one animation.
pub const MAX_FRAMES: usize = 4000;
/// Decoded RGBA bytes kept for one animation.
pub const MAX_BYTES: usize = 512 * 1024 * 1024;

/// An animation formed from `frames`, under the frame and memory caps.
/// A single frame is not an animation.
fn collect(frames: image::Frames<'_>) -> Result<FrameTimeline, String> {
    let mut handles = Vec::new();
    let mut delays = Vec::new();
    let mut bytes = 0usize;
    for frame in frames {
        let frame = frame.map_err(|e| e.to_string())?;
        let buffer = frame.buffer();
        bytes = bytes.saturating_add(buffer.as_raw().len());
        if handles.len() >= MAX_FRAMES || bytes > MAX_BYTES {
            return Err("animation too large".into());
        }
        handles.push(cosmic::widget::image::Handle::from_rgba(
            buffer.width(),
            buffer.height(),
            buffer.clone().into_raw(),
        ));
        delays.push(Duration::from(frame.delay()));
    }
    if handles.len() < 2 {
        return Err("not animated".into());
    }
    Ok(FrameTimeline {
        frames: handles,
        delays,
    })
}

pub fn load_gif(path: &Path) -> Result<FrameTimeline, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let decoder =
        image::codecs::gif::GifDecoder::new(BufReader::new(file)).map_err(|e| e.to_string())?;
    collect(decoder.into_frames())
}

/// Animated WebP. A still WebP is "not animated".
pub fn load_webp(path: &Path) -> Result<FrameTimeline, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let decoder =
        image::codecs::webp::WebPDecoder::new(BufReader::new(file)).map_err(|e| e.to_string())?;
    if !decoder.has_animation() {
        return Err("not animated".into());
    }
    collect(decoder.into_frames())
}

/// APNG. A plain PNG is "not animated".
pub fn load_apng(path: &Path) -> Result<FrameTimeline, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let decoder =
        image::codecs::png::PngDecoder::new(BufReader::new(file)).map_err(|e| e.to_string())?;
    if !decoder.is_apng().map_err(|e| e.to_string())? {
        return Err("not animated".into());
    }
    collect(decoder.apng().map_err(|e| e.to_string())?.into_frames())
}

/// The animation decoder for a MIME type, when that format can animate.
/// Loads one animation file.
pub type Loader = fn(&Path) -> Result<FrameTimeline, String>;

pub fn loader_for(mime: &str) -> Option<Loader> {
    match mime {
        "image/gif" => Some(load_gif),
        "image/webp" => Some(load_webp),
        "image/png" | "image/apng" => Some(load_apng),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_advances_and_wraps() {
        let handles = vec![
            cosmic::widget::image::Handle::from_rgba(1, 1, vec![0, 0, 0, 255]),
            cosmic::widget::image::Handle::from_rgba(1, 1, vec![255, 255, 255, 255]),
        ];
        let timeline = FrameTimeline {
            frames: handles,
            delays: vec![
                std::time::Duration::from_millis(50),
                std::time::Duration::ZERO,
            ],
        };
        let (i1, d1) = timeline.advance(0);
        assert_eq!((i1, d1), (1, std::time::Duration::from_millis(100))); // 0-delay defaults to 100ms
        let (i2, _) = timeline.advance(1);
        assert_eq!(i2, 0); // wraps
    }

    fn asset(name: &str) -> std::path::PathBuf {
        let p = std::path::PathBuf::from("assets").join(name);
        assert!(p.exists(), "{name} missing; see assets/README.md");
        p
    }

    /// The red, green, blue fixtures: first pixel of each frame.
    fn first_pixels(t: &FrameTimeline) -> Vec<[u8; 3]> {
        t.frames
            .iter()
            .map(|h| match h {
                cosmic::widget::image::Handle::Rgba { pixels, .. } => {
                    [pixels[0], pixels[1], pixels[2]]
                }
                _ => panic!("not an rgba handle"),
            })
            .collect()
    }

    #[test]
    fn animated_webp_plays_all_its_frames_in_order() {
        let t = load_webp(&asset("test-anim.webp")).unwrap();
        assert_eq!(t.frames.len(), 3);
        let px = first_pixels(&t);
        assert!(px[0][0] > 200 && px[0][1] < 60, "{px:?}");
        assert!(px[1][1] > 100 && px[1][0] < 60, "{px:?}");
        assert!(px[2][2] > 200 && px[2][0] < 60, "{px:?}");
        assert!(
            t.delays.iter().all(|d| *d == Duration::from_millis(100)),
            "{:?}",
            t.delays
        );
    }

    #[test]
    fn apng_plays_all_its_frames_in_order() {
        let t = load_apng(&asset("test-anim.apng")).unwrap();
        assert_eq!(t.frames.len(), 3);
        let px = first_pixels(&t);
        assert!(px[0][0] > 200 && px[0][1] < 60, "{px:?}");
        assert!(px[1][1] > 100 && px[1][0] < 60, "{px:?}");
        assert!(px[2][2] > 200 && px[2][0] < 60, "{px:?}");
        assert!(
            t.delays.iter().all(|d| *d == Duration::from_millis(100)),
            "{:?}",
            t.delays
        );
    }

    #[test]
    fn still_webp_and_plain_png_are_not_animations() {
        let dir = tempfile::tempdir().unwrap();
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
        let webp = dir.path().join("still.webp");
        img.save_with_format(&webp, image::ImageFormat::WebP)
            .unwrap();
        assert_eq!(load_webp(&webp).unwrap_err(), "not animated");
        let png = dir.path().join("plain.png");
        img.save_with_format(&png, image::ImageFormat::Png).unwrap();
        assert_eq!(load_apng(&png).unwrap_err(), "not animated");
    }

    #[test]
    fn damaged_animations_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        for (name, load) in [
            ("a.webp", load_webp as Loader),
            ("a.png", load_apng),
            ("a.gif", load_gif),
        ] {
            let p = dir.path().join(name);
            std::fs::write(&p, b"garbage that is no image").unwrap();
            assert!(load(&p).is_err(), "{name}");
        }
        let bytes = std::fs::read(asset("test-anim.webp")).unwrap();
        let p = dir.path().join("cut.webp");
        std::fs::write(&p, &bytes[..bytes.len() - 60]).unwrap();
        assert!(load_webp(&p).is_err());
    }

    #[test]
    fn loaders_are_picked_by_mime() {
        assert!(loader_for("image/gif").is_some());
        assert!(loader_for("image/webp").is_some());
        assert!(loader_for("image/png").is_some());
        assert!(loader_for("image/apng").is_some());
        assert!(loader_for("image/jpeg").is_none());
    }
}
