//! Video and audio playback through a GStreamer `playbin`.
//!
//! Video frames reach the UI through an RGBA `appsink`; audio goes to the
//! default sink. A [`Player`] owns its pipeline and tears it down (state
//! `Null`) when dropped, so replacing or closing the viewer silences it.

use crate::registry::{Rank, Viewer};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use mime::Mime;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Seek step for the Left/Right keys.
pub const SEEK_STEP_SECS: i64 = 5;

/// Environment variable naming a GStreamer element (e.g. `fakesink`) to use
/// instead of the default audio sink, for hosts without an audio server.
pub const AUDIO_SINK_ENV: &str = "COSMIC_EXT_PREVIEWER_AUDIO_SINK";

pub struct MediaViewer;

impl Viewer for MediaViewer {
    fn id(&self) -> &'static str {
        "media"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        let _ = path;
        match mime.type_() {
            mime::VIDEO | mime::AUDIO => Rank::Preferred,
            _ => Rank::None,
        }
    }
}

/// `m:ss`, or `h:mm:ss` from one hour up, rounded to the nearest second so a
/// 1.997 s clip reads 0:02 rather than 0:01.
pub fn format_clock(d: Duration) -> String {
    let total = (d.as_millis() as u64 + 500) / 1000;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `position / duration`, with `--:--` while the duration is unknown.
pub fn transport_label(position: Duration, duration: Option<Duration>) -> String {
    let total = duration.map_or_else(|| "--:--".to_string(), format_clock);
    format!("{} / {total}", format_clock(position))
}

/// Playback position after seeking `delta_secs` from `position`, clamped to
/// the start and (when known) the end of the media.
pub fn seek_target(position: Duration, duration: Option<Duration>, delta_secs: i64) -> Duration {
    let target = if delta_secs < 0 {
        position.saturating_sub(Duration::from_secs(delta_secs.unsigned_abs()))
    } else {
        position + Duration::from_secs(delta_secs as u64)
    };
    duration.map_or(target, |d| target.min(d))
}

/// Fraction of the media played, 0.0 to 1.0.
pub fn progress_fraction(position: Duration, duration: Option<Duration>) -> f32 {
    match duration {
        Some(d) if !d.is_zero() => (position.as_secs_f32() / d.as_secs_f32()).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// Descriptive tags and embedded cover art, as raw encoded image bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub cover: Option<Vec<u8>>,
}

impl Tags {
    pub fn from_taglist(list: &gst::TagListRef) -> Self {
        let text = |value: Option<&str>| value.map(str::to_owned).filter(|s| !s.trim().is_empty());
        let image = |sample: Option<gst::Sample>| {
            let buffer = sample?.buffer_owned()?;
            let map = buffer.map_readable().ok()?;
            Some(map.as_slice().to_vec())
        };
        Self {
            title: text(list.get::<gst::tags::Title>().as_ref().map(|v| v.get())),
            artist: text(list.get::<gst::tags::Artist>().as_ref().map(|v| v.get())),
            album: text(list.get::<gst::tags::Album>().as_ref().map(|v| v.get())),
            cover: image(list.get::<gst::tags::Image>().map(|v| v.get().to_owned())).or_else(
                || {
                    image(
                        list.get::<gst::tags::PreviewImage>()
                            .map(|v| v.get().to_owned()),
                    )
                },
            ),
        }
    }

    /// Fills the fields still unset from `other`.
    pub fn merge(&mut self, other: Tags) {
        self.title = self.title.take().or(other.title);
        self.artist = self.artist.take().or(other.artist);
        self.album = self.album.take().or(other.album);
        self.cover = self.cover.take().or(other.cover);
    }
}

/// One decoded video frame. The image handle is made once, on the streaming
/// thread, so every redraw of the same frame reuses it (one upload, no copy).
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA pixels.
    pub handle: cosmic::widget::image::Handle,
}

fn frame_from_sample(sample: &gst::Sample) -> Option<Frame> {
    let caps = sample.caps()?;
    let info = gst_video::VideoInfo::from_caps(caps).ok()?;
    let frame = gst_video::VideoFrameRef::from_buffer_ref_readable(sample.buffer()?, &info).ok()?;
    let (width, height) = (info.width() as usize, info.height() as usize);
    let stride = info.stride()[0] as usize;
    let plane = frame.plane_data(0).ok()?;
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        rgba.extend_from_slice(plane.get(row * stride..row * stride + width * 4)?);
    }
    let (width, height) = (width as u32, height as u32);
    Some(Frame {
        width,
        height,
        handle: cosmic::widget::image::Handle::from_rgba(width, height, rgba),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Playing,
    Paused,
    /// Reached the end; toggling restarts from the beginning.
    Ended,
}

pub struct Player {
    pipeline: gst::Element,
    latest_frame: Arc<Mutex<Option<Frame>>>,
    pub state: PlayState,
    pub position: Duration,
    pub duration: Option<Duration>,
    pub tags: Tags,
    /// Decoded `tags.cover`, ready to draw.
    pub cover: Option<cosmic::widget::image::Handle>,
    /// Whether `tags.cover` has been decoded, successfully or not.
    cover_tried: bool,
    /// Most recent video frame; stays `None` for audio-only media.
    pub frame: Option<Frame>,
    /// The file is sound only, by its type: no frame will come.
    pub audio_only: bool,
}

/// Cover art bytes as a drawable image; `None` when they do not decode.
fn decode_cover(bytes: &[u8]) -> Option<cosmic::widget::image::Handle> {
    let rgba = ::image::load_from_memory(bytes).ok()?.to_rgba8();
    Some(cosmic::widget::image::Handle::from_rgba(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
    ))
}

/// Decodes the cover the first time its bytes are present. A cover that
/// fails is not decoded again: the player is polled 30 times a second.
fn decode_cover_once<H>(
    cover: &mut Option<H>,
    tried: &mut bool,
    bytes: Option<&[u8]>,
    decode: impl FnOnce(&[u8]) -> Option<H>,
) {
    if !*tried && let Some(bytes) = bytes {
        *tried = true;
        *cover = decode(bytes);
    }
}

fn to_duration(t: Option<gst::ClockTime>) -> Option<Duration> {
    t.map(|t| Duration::from_nanos(t.nseconds()))
}

/// GStreamer's message for the failure; the element path and source line in
/// `debug()` are left out of what the user sees.
fn error_text(err: &gst::message::Error) -> String {
    err.error().to_string()
}

impl Player {
    /// Opens `path` and starts playing. Audio goes to the sink named by
    /// [`AUDIO_SINK_ENV`] when set, else the default sink.
    pub fn open(path: &Path) -> Result<Self, String> {
        // Unit tests never open the host's audio device.
        #[cfg(test)]
        let sink = Some("fakesink".to_string());
        #[cfg(not(test))]
        let sink = std::env::var(AUDIO_SINK_ENV).ok().filter(|s| !s.is_empty());
        Self::open_with_audio_sink(path, sink.as_deref())
    }

    pub fn open_with_audio_sink(path: &Path, audio_sink: Option<&str>) -> Result<Self, String> {
        gst::init().map_err(|e| format!("GStreamer unavailable: {e}"))?;
        let uri = gst::glib::filename_to_uri(path, None)
            .map_err(|e| format!("cannot address file: {e}"))?;
        let pipeline = gst::ElementFactory::make("playbin")
            .property("uri", uri.as_str())
            .build()
            .map_err(|_| {
                "GStreamer playbin is missing (install gstreamer1.0-plugins-base)".to_string()
            })?;

        let latest_frame: Arc<Mutex<Option<Frame>>> = Arc::new(Mutex::new(None));
        let store = {
            let slot = Arc::clone(&latest_frame);
            move |sample: gst::Sample| {
                if let Some(frame) = frame_from_sample(&sample)
                    && let Ok(mut slot) = slot.lock()
                {
                    *slot = Some(frame);
                }
            }
        };
        let (on_sample, on_preroll) = (store.clone(), store);
        let video_sink = gst_app::AppSink::builder()
            .caps(
                &gst::Caps::builder("video/x-raw")
                    .field("format", "RGBA")
                    .build(),
            )
            .max_buffers(2)
            .drop(true)
            .callbacks(
                gst_app::AppSinkCallbacks::builder()
                    .new_sample(move |sink| {
                        on_sample(sink.pull_sample().map_err(|_| gst::FlowError::Eos)?);
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .new_preroll(move |sink| {
                        on_preroll(sink.pull_preroll().map_err(|_| gst::FlowError::Eos)?);
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .build(),
            )
            .build();
        pipeline.set_property("video-sink", &video_sink);
        if let Some(name) = audio_sink {
            let sink = gst::ElementFactory::make(name)
                .build()
                .map_err(|_| format!("audio sink {name:?} is not available"))?;
            // Sinks such as fakesink default to free-running; playback must
            // follow the clock like a real audio device.
            if sink.has_property("sync", Some(bool::static_type())) {
                sink.set_property("sync", true);
            }
            pipeline.set_property("audio-sink", &sink);
        }

        let mut player = Self {
            pipeline,
            latest_frame,
            state: PlayState::Playing,
            position: Duration::ZERO,
            duration: None,
            tags: Tags::default(),
            cover: None,
            cover_tried: false,
            frame: None,
            audio_only: false,
        };
        // On failure `player` drops here and releases the half-built pipeline.
        if player.pipeline.set_state(gst::State::Playing).is_err() {
            return Err(player
                .poll()
                .err()
                .unwrap_or_else(|| "could not start playback".to_string()));
        }
        Ok(player)
    }

    /// Drains pipeline messages and refreshes frame, position and duration.
    /// An `Err` is a fatal playback error (undecodable file, missing plugin).
    pub fn poll(&mut self) -> Result<(), String> {
        if let Some(bus) = self.pipeline.bus() {
            while let Some(msg) = bus.pop() {
                match msg.view() {
                    gst::MessageView::Error(err) => return Err(error_text(err)),
                    gst::MessageView::Eos(_) => {
                        self.state = PlayState::Ended;
                        let _ = self.pipeline.set_state(gst::State::Paused);
                    }
                    gst::MessageView::Tag(tag) => {
                        self.tags.merge(Tags::from_taglist(tag.tags().as_ref()));
                    }
                    _ => {}
                }
            }
        }
        decode_cover_once(
            &mut self.cover,
            &mut self.cover_tried,
            self.tags.cover.as_deref(),
            decode_cover,
        );
        if let Ok(mut slot) = self.latest_frame.lock()
            && let Some(frame) = slot.take()
        {
            self.frame = Some(frame);
        }
        if let Some(d) = to_duration(self.pipeline.query_duration::<gst::ClockTime>()) {
            self.duration = Some(d);
        }
        match self.state {
            PlayState::Ended => self.position = self.duration.unwrap_or(self.position),
            _ => {
                if let Some(p) = to_duration(self.pipeline.query_position::<gst::ClockTime>()) {
                    self.position = p;
                }
            }
        }
        Ok(())
    }

    /// Pauses a playing stream, resumes a paused one, restarts an ended one.
    pub fn toggle(&mut self) {
        match self.state {
            PlayState::Playing => {
                let _ = self.pipeline.set_state(gst::State::Paused);
                self.state = PlayState::Paused;
            }
            PlayState::Paused => {
                let _ = self.pipeline.set_state(gst::State::Playing);
                self.state = PlayState::Playing;
            }
            PlayState::Ended => {
                self.seek_to(Duration::ZERO);
                let _ = self.pipeline.set_state(gst::State::Playing);
                self.state = PlayState::Playing;
            }
        }
    }

    pub fn seek_by(&mut self, delta_secs: i64) {
        let target = seek_target(self.position, self.duration, delta_secs);
        if self.state == PlayState::Ended {
            self.state = PlayState::Paused;
        }
        self.seek_to(target);
    }

    fn seek_to(&mut self, target: Duration) {
        let nanos = u64::try_from(target.as_nanos()).unwrap_or(u64::MAX);
        let seeked = self.pipeline.seek_simple(
            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
            gst::ClockTime::from_nseconds(nanos),
        );
        if seeked.is_ok() {
            self.position = target;
        }
    }

    pub fn is_playing(&self) -> bool {
        self.state == PlayState::Playing
    }

    /// Weak handle to the pipeline, to observe teardown. Test hook.
    #[cfg(test)]
    pub(crate) fn pipeline_handle(&self) -> gst::glib::WeakRef<gst::Element> {
        self.pipeline.downgrade()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const TIMEOUT: Duration = Duration::from_secs(10);

    fn fixture(name: &str) -> std::path::PathBuf {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join(name);
        assert!(p.exists(), "missing fixture {}", p.display());
        p
    }

    fn open_silent(name: &str) -> Player {
        Player::open_with_audio_sink(&fixture(name), Some("fakesink")).expect("open fixture")
    }

    /// Polls until `done` holds, failing loudly on a playback error or timeout.
    fn pump(player: &mut Player, what: &str, done: impl Fn(&Player) -> bool) {
        let start = Instant::now();
        while !done(player) {
            player
                .poll()
                .unwrap_or_else(|e| panic!("playback error: {e}"));
            assert!(start.elapsed() < TIMEOUT, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn claims_video_and_audio_only() {
        let v = MediaViewer;
        let rank = |m: &str| v.supports(&m.parse().unwrap(), Path::new("/x"));
        assert_eq!(rank("video/mp4"), Rank::Preferred);
        assert_eq!(rank("video/x-matroska"), Rank::Preferred);
        assert_eq!(rank("audio/mpeg"), Rank::Preferred);
        assert_eq!(rank("audio/ogg"), Rank::Preferred);
        assert_eq!(rank("image/png"), Rank::None);
        assert_eq!(rank("text/plain"), Rank::None);
        assert_eq!(rank("application/pdf"), Rank::None);
    }

    #[test]
    fn clock_format() {
        assert_eq!(format_clock(Duration::ZERO), "0:00");
        assert_eq!(format_clock(Duration::from_millis(499)), "0:00");
        assert_eq!(format_clock(Duration::from_millis(500)), "0:01");
        assert_eq!(format_clock(Duration::from_millis(1997)), "0:02");
        assert_eq!(format_clock(Duration::from_millis(59_400)), "0:59");
        assert_eq!(format_clock(Duration::from_millis(59_999)), "1:00");
        assert_eq!(format_clock(Duration::from_secs(60)), "1:00");
        assert_eq!(format_clock(Duration::from_secs(3599)), "59:59");
        assert_eq!(format_clock(Duration::from_secs(3600)), "1:00:00");
        assert_eq!(
            format_clock(Duration::from_secs(3 * 3600 + 7 * 60 + 9)),
            "3:07:09"
        );
    }

    #[test]
    fn transport_label_without_duration() {
        assert_eq!(
            transport_label(Duration::from_secs(3), Some(Duration::from_secs(125))),
            "0:03 / 2:05"
        );
        assert_eq!(
            transport_label(Duration::from_secs(3), None),
            "0:03 / --:--"
        );
    }

    #[test]
    fn seek_target_clamps_both_ends() {
        let d = Some(Duration::from_secs(12));
        let s = Duration::from_secs;
        assert_eq!(seek_target(s(7), d, 5), s(12));
        assert_eq!(seek_target(s(2), d, 5), s(7));
        assert_eq!(seek_target(s(2), d, -5), s(0));
        assert_eq!(seek_target(s(9), d, -5), s(4));
        assert_eq!(seek_target(s(9), None, 5), s(14));
    }

    #[test]
    fn progress_fraction_is_bounded() {
        let s = Duration::from_secs;
        assert_eq!(progress_fraction(s(5), Some(s(10))), 0.5);
        assert_eq!(progress_fraction(s(20), Some(s(10))), 1.0);
        assert_eq!(progress_fraction(s(5), None), 0.0);
        assert_eq!(progress_fraction(s(5), Some(Duration::ZERO)), 0.0);
    }

    #[test]
    fn a_cover_that_fails_to_decode_is_tried_once() {
        let corrupt: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 0, 0, 0, 0];
        let (mut cover, mut tried, mut decodes) = (None, false, 0);
        for _ in 0..30 {
            decode_cover_once(&mut cover, &mut tried, Some(corrupt), |b| {
                decodes += 1;
                decode_cover(b)
            });
        }
        assert!(cover.is_none());
        assert_eq!(decodes, 1);
    }

    #[test]
    fn cover_bytes_arriving_late_are_decoded() {
        let (mut cover, mut tried, mut decodes) = (None, false, 0);
        decode_cover_once(&mut cover, &mut tried, None, |_| -> Option<()> {
            decodes += 1;
            None
        });
        assert_eq!(decodes, 0, "nothing to decode before the tag arrives");
        decode_cover_once(&mut cover, &mut tried, Some(&[1]), |_| Some(()));
        assert_eq!(cover, Some(()));
    }

    #[test]
    fn tags_and_cover_art_come_from_the_file() {
        let mut p = open_silent("test-audio-art.mp3");
        pump(&mut p, "tags", |p| {
            p.tags.title.is_some() && p.tags.cover.is_some()
        });
        assert_eq!(p.tags.title.as_deref(), Some("Test Tone"));
        assert_eq!(p.tags.artist.as_deref(), Some("Test Artist"));
        assert_eq!(p.tags.album.as_deref(), Some("Test Album"));
        let cover = p.tags.cover.as_deref().unwrap();
        assert_eq!(&cover[..2], &[0xff, 0xd8], "cover is a JPEG");
        assert!(p.frame.is_none(), "audio has no video frame");
    }

    #[test]
    fn tagged_audio_without_art_has_no_cover() {
        let mut p = open_silent("test-audio.ogg");
        pump(&mut p, "tags", |p| p.tags.title.is_some());
        assert_eq!(p.tags.artist.as_deref(), Some("Test Artist"));
        assert_eq!(p.tags.cover, None);
        pump(&mut p, "duration", |p| p.duration.is_some());
        let d = p.duration.unwrap();
        assert!((1.8..2.3).contains(&d.as_secs_f32()), "duration {d:?}");
    }

    #[test]
    fn video_frames_arrive_with_real_pixels() {
        let mut p = open_silent("test-video.webm");
        pump(&mut p, "first frame", |p| p.frame.is_some());
        let f = p.frame.as_ref().unwrap();
        assert_eq!((f.width, f.height), (320, 180));
        let cosmic::widget::image::Handle::Rgba { pixels, .. } = &f.handle else {
            panic!("frame handle is not raw RGBA");
        };
        assert_eq!(pixels.len(), 320 * 180 * 4);
        // The SMPTE pattern is not a flat colour.
        let first = &pixels[..4];
        assert!(pixels.chunks(4).any(|px| px != first));
        pump(&mut p, "duration", |p| p.duration.is_some());
        let d = p.duration.unwrap().as_secs_f32();
        assert!((1.8..2.3).contains(&d), "duration {d}");
    }

    #[test]
    fn a_paused_video_keeps_one_image_handle() {
        let mut p = open_silent("test-video.webm");
        pump(&mut p, "first frame", |p| p.frame.is_some());
        p.toggle();
        std::thread::sleep(Duration::from_millis(300));
        p.poll().unwrap();
        let id = p.frame.as_ref().unwrap().handle.id();
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(40));
            p.poll().unwrap();
            assert_eq!(p.frame.as_ref().unwrap().handle.id(), id);
        }
    }

    #[test]
    fn position_advances_while_playing_and_freezes_when_paused() {
        let mut p = open_silent("test-video.webm");
        pump(&mut p, "playback", |p| {
            p.position > Duration::from_millis(100)
        });
        p.toggle();
        assert_eq!(p.state, PlayState::Paused);
        // Let the pause settle, then the position must hold still.
        std::thread::sleep(Duration::from_millis(300));
        p.poll().unwrap();
        let held = p.position;
        std::thread::sleep(Duration::from_millis(400));
        p.poll().unwrap();
        assert_eq!(p.position, held);
        p.toggle();
        assert_eq!(p.state, PlayState::Playing);
        pump(&mut p, "resume", |p| {
            p.position > held + Duration::from_millis(100)
        });
    }

    #[test]
    fn seek_moves_the_position_and_clamps_at_the_end() {
        let mut p = open_silent("test-audio.ogg");
        pump(&mut p, "duration", |p| p.duration.is_some());
        p.toggle();
        p.seek_by(1);
        p.poll().unwrap();
        assert!(p.position >= Duration::from_millis(900), "{:?}", p.position);
        p.seek_by(SEEK_STEP_SECS);
        assert_eq!(p.position, p.duration.unwrap());
        p.seek_by(-SEEK_STEP_SECS);
        assert_eq!(p.position, Duration::ZERO);
    }

    #[test]
    fn playback_ends_and_toggle_restarts() {
        let mut p = open_silent("test-audio.ogg");
        pump(&mut p, "end of stream", |p| p.state == PlayState::Ended);
        assert_eq!(Some(p.position), p.duration);
        p.toggle();
        assert_eq!(p.state, PlayState::Playing);
        assert!(p.position < Duration::from_secs(1));
    }

    #[test]
    fn dropping_the_player_stops_the_pipeline() {
        let mut p = open_silent("test-audio-art.mp3");
        pump(&mut p, "playback", |p| {
            p.position > Duration::from_millis(100)
        });
        let handle = p.pipeline_handle();
        let pipeline = handle.upgrade().expect("pipeline alive while playing");
        pump(&mut p, "Playing state", |_| {
            pipeline.current_state() == gst::State::Playing
        });
        drop(p);
        assert_eq!(pipeline.current_state(), gst::State::Null);
    }

    /// Opens `path` and polls until playback fails, returning the reason.
    fn failure_reason(path: &Path) -> String {
        let mut p = match Player::open_with_audio_sink(path, Some("fakesink")) {
            Ok(p) => p,
            Err(reason) => return reason,
        };
        let start = Instant::now();
        loop {
            if let Err(reason) = p.poll() {
                return reason;
            }
            assert!(
                start.elapsed() < TIMEOUT,
                "no error reported for {}",
                path.display()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn undecodable_file_reports_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("broken.mp4");
        std::fs::write(&bad, b"this is not a media file at all, just text").unwrap();
        assert!(!failure_reason(&bad).is_empty());
    }

    #[test]
    fn missing_file_reports_an_error() {
        assert!(!failure_reason(Path::new("/nonexistent/clip.webm")).is_empty());
    }

    #[test]
    fn unknown_audio_sink_is_a_reason_not_a_panic() {
        let err =
            Player::open_with_audio_sink(&fixture("test-audio.ogg"), Some("no-such-gst-element"))
                .err()
                .expect("must fail");
        assert!(err.contains("no-such-gst-element"), "{err}");
    }
}
