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

pub fn load_gif(path: &Path) -> Result<FrameTimeline, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let reader = BufReader::new(file);
    let decoder = image::codecs::gif::GifDecoder::new(reader).map_err(|e| e.to_string())?;
    let mut frames = Vec::new();
    let mut delays = Vec::new();
    for frame in decoder.into_frames() {
        let frame = frame.map_err(|e| e.to_string())?;
        let buffer = frame.buffer();
        frames.push(cosmic::widget::image::Handle::from_rgba(
            buffer.width(),
            buffer.height(),
            buffer.clone().into_raw(),
        ));
        delays.push(Duration::from(frame.delay()));
    }
    if frames.len() < 2 {
        return Err("not animated".into());
    }
    Ok(FrameTimeline { frames, delays })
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
}
