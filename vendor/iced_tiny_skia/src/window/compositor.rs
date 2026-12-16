use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::damage;
use crate::graphics::error::{self, Error};
use crate::graphics::{self, Shell, Viewport};
use crate::{Layer, Renderer, Settings};

use std::collections::VecDeque;
use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: Settings,
}

/// The layer history the damage diff compares against.
///
/// softbuffer's Wayland backend rotates TWO shm buffers: `buffer_mut()`
/// always maps the back slot, and every `present_with_damage` swaps
/// front/back and advances the per-buffer ages (`.cargo-vendor/softbuffer
/// src/wayland/mod.rs:173,196-201`). `Buffer::age()` therefore means
/// "this buffer's contents are N presents old", and the frame at index
/// `age - 1` of this history (index 0 = most recently PRESENTED frame) is
/// what the mapped buffer actually holds.
///
/// That correspondence only holds if entries are recorded for presented
/// frames EXACTLY: skipping a present (empty damage) must not record,
/// because softbuffer neither swaps nor ages on a skipped frame.
#[derive(Debug)]
pub struct FrameHistory {
    layers: VecDeque<Vec<Layer>>,
    max_age: u8,
}

impl FrameHistory {
    fn new() -> Self {
        Self {
            layers: VecDeque::new(),
            max_age: 0,
        }
    }

    fn clear(&mut self) {
        self.layers.clear();
    }

    /// The layers held by the buffer reporting `age`, if any history for it
    /// exists (`age == 0` means the buffer was never presented).
    fn reference(&mut self, age: u8) -> Option<&Vec<Layer>> {
        self.max_age = self.max_age.max(age);
        // Never truncate while no aged buffer has been seen yet: a fresh
        // buffer mapping at age 0 must not wipe the history recorded for
        // the other rotating buffer.
        if self.max_age > 0 {
            self.layers.truncate(self.max_age as usize);
        }

        if age > 0 {
            self.layers.get(age as usize - 1)
        } else {
            None
        }
    }

    /// Record the layers of a frame that is being PRESENTED. Must not be
    /// called for frames whose present is skipped (empty damage).
    fn record(&mut self, layers: &[Layer]) {
        self.layers.push_front(layers.to_vec());
    }
}

pub struct Surface {
    window: softbuffer::Surface<
        Box<dyn compositor::Display>,
        Box<dyn compositor::Window>,
    >,
    clip_mask: tiny_skia::Mask,
    history: FrameHistory,
    background_color: Color,
}

impl crate::graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display,
        _compatible_window: impl compositor::Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        match backend {
            None | Some("tiny-skia") | Some("tiny_skia") => {
                Ok(new(settings.into(), display))
            }
            Some(backend) => Err(Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let window = softbuffer::Surface::new(
            &self.context,
            Box::new(window.clone()) as _,
        )
        .expect("Create softbuffer surface for window");

        let mut surface = Surface {
            window,
            clip_mask: tiny_skia::Mask::new(1, 1).expect("Create clip mask"),
            history: FrameHistory::new(),
            background_color: Color::TRANSPARENT,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.clip_mask =
            tiny_skia::Mask::new(width, height).expect("Create clip mask");
        surface.history.clear();
    }

    fn information(&self) -> Information {
        Information {
            adapter: String::from("CPU"),
            backend: String::from("tiny-skia"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

pub fn new(
    settings: Settings,
    display: impl compositor::Display,
) -> Compositor {
    #[allow(unsafe_code)]
    let context = softbuffer::Context::new(Box::new(display) as _)
        .expect("Create softbuffer context");

    Compositor { context, settings }
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let physical_size = viewport.physical_size();

    let mut buffer = surface
        .window
        .buffer_mut()
        .map_err(|_| compositor::SurfaceError::Lost)?;

    let last_layers = surface.history.reference(buffer.age());

    let damage = last_layers
        .and_then(|last_layers| {
            (surface.background_color == background_color).then(|| {
                damage::diff(
                    last_layers,
                    renderer.layers(),
                    |layer| vec![layer.bounds],
                    Layer::damage,
                )
            })
        })
        .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);

    if damage.is_empty() {
        // Nothing changed: skip the paint AND the commit. `Buffer::present`
        // attaches the buffer and reports full-surface damage, which would
        // make the compositor recomposite the whole window for no reason.
        // Crucially, nothing is recorded either: softbuffer does not swap
        // its rotating buffers or advance their ages without a present, so
        // recording here would desynchronize `FrameHistory` from the
        // buffers and misaim every later partial diff.
        return Ok(());
    }

    surface.history.record(renderer.layers());
    surface.background_color = background_color;

    let scale_factor = viewport.scale_factor() as f32;
    let damage: Vec<Rectangle> = damage::group(
        damage,
        Rectangle::with_size(viewport.logical_size()),
    )
    .into_iter()
    .map(|region| snap_outward(region, scale_factor))
    .collect();

    let mut pixels = tiny_skia::PixmapMut::from_bytes(
        bytemuck::cast_slice_mut(&mut buffer),
        physical_size.width,
        physical_size.height,
    )
    .expect("Create pixel map");

    renderer.draw(
        &mut pixels,
        &mut surface.clip_mask,
        viewport,
        &damage,
        background_color,
    );

    // Pass the computed damage through to softbuffer: plain `Buffer::present`
    // damages the whole surface, forcing the compositor to recomposite (and
    // visibly flash) the entire window on every commit.
    let rects = damage_rects(&damage, scale_factor, physical_size);

    on_pre_present();
    buffer
        .present_with_damage(&rects)
        .map_err(|_| compositor::SurfaceError::Lost)
}

/// Grow a logical damage rectangle to whole physical pixels. The repaint
/// clears each region with a non-antialiased fill, which skips pixels whose
/// center lies outside the region; content drawn at a fractional position
/// (a centered image, say) touches those edge pixels, and they would keep
/// stale color once that content moves away.
fn snap_outward(region: Rectangle, scale_factor: f32) -> Rectangle {
    let x0 = (region.x * scale_factor).floor();
    let y0 = (region.y * scale_factor).floor();
    let x1 = ((region.x + region.width) * scale_factor).ceil();
    let y1 = ((region.y + region.height) * scale_factor).ceil();
    Rectangle {
        x: x0 / scale_factor,
        y: y0 / scale_factor,
        width: (x1 - x0) / scale_factor,
        height: (y1 - y0) / scale_factor,
    }
}

/// Convert logical-space damage rectangles into physical [`softbuffer::Rect`]s,
/// rounding outward and clamping to the buffer so every region covers every
/// touched pixel, is at least one pixel in size, and never falls out of
/// bounds (softbuffer rejects out-of-range rects).
fn damage_rects(
    damage: &[Rectangle],
    scale_factor: f32,
    physical_size: Size<u32>,
) -> Vec<softbuffer::Rect> {
    damage
        .iter()
        .filter_map(|region| {
            let start_x = (region.x * scale_factor).floor().max(0.0);
            let start_y = (region.y * scale_factor).floor().max(0.0);
            let end_x = ((region.x + region.width) * scale_factor)
                .ceil()
                .min(physical_size.width as f32);
            let end_y = ((region.y + region.height) * scale_factor)
                .ceil()
                .min(physical_size.height as f32);

            let width = NonZeroU32::new((end_x - start_x).max(1.0) as u32)?;
            let height = NonZeroU32::new((end_y - start_y).max(1.0) as u32)?;

            if start_x >= physical_size.width as f32 || start_y >= physical_size.height as f32 {
                return None;
            }

            Some(softbuffer::Rect {
                x: start_x as u32,
                y: start_y as u32,
                width,
                height,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Point;

    fn assert_rect(actual: &[softbuffer::Rect], expected: &[(u32, u32, u32, u32)]) {
        assert_eq!(actual.len(), expected.len());
        for (actual, (x, y, width, height)) in actual.iter().zip(expected) {
            assert_eq!(
                (actual.x, actual.y, actual.width.get(), actual.height.get()),
                (*x, *y, *width, *height)
            );
        }
    }

    /// Mirrors softbuffer's Wayland two-buffer rotation
    /// (`.cargo-vendor/softbuffer src/wayland/mod.rs:79,134-232`): the back
    /// slot is always the one `buffer_mut()` maps; a present swaps the
    /// slots, sets the new front's age to 1, and bumps the new back's age.
    struct Rotation {
        age: [u8; 2],
        holds: [Option<u32>; 2],
        front: usize,
    }

    impl Rotation {
        fn new() -> Self {
            Self {
                age: [0, 0],
                holds: [None, None],
                front: 0,
            }
        }

        fn map_back(&self) -> (u8, Option<u32>) {
            let back = 1 - self.front;
            (self.age[back], self.holds[back])
        }

        fn paint_and_present(&mut self, frame: u32) {
            let back = 1 - self.front;
            self.holds[back] = Some(frame);
            let front = std::mem::replace(&mut self.front, back);
            self.age[back] = 1;
            if self.age[front] != 0 {
                self.age[front] += 1;
            }
        }
    }

    fn frame_layers(tag: u32) -> Vec<Layer> {
        vec![Layer {
            bounds: Rectangle::new(Point::ORIGIN, Size::new(tag as f32, 1.0)),
            quads: vec![],
            primitives: vec![],
            images: vec![],
            text: vec![],
        }]
    }

    fn tag_of(layers: &Vec<Layer>) -> u32 {
        layers[0].bounds.width as u32
    }

    /// The frame `FrameHistory::reference(age)` returns must always be the
    /// frame whose pixels the mapped back buffer actually holds, across
    /// any interleaving of presents and empty-damage skips.
    #[test]
    fn frame_history_stays_locked_to_buffer_rotation() {
        let mut rotation = Rotation::new();
        let mut history = FrameHistory::new();

        // Frame tags model the frame contents: the `1,2,1` revert makes the
        // skip happen while the last presented frame differs from the
        // reference, which is exactly when a mismanaged history becomes
        // observable; repeats model unchanged frames (empty damage).
        for tag in [1u32, 2, 1, 2, 2, 3, 3, 3, 4, 5, 5, 6, 7, 7] {
            let (age, holds) = rotation.map_back();

            let reference = history.reference(age);
            if age > 0 {
                let expected = holds.expect("aged buffer must hold a frame");
                assert_eq!(tag_of(reference.expect("history for aged buffer")), expected,
                    "reference desynced from the rotating buffers at frame {tag}");
            }

            let unchanged = age > 0 && holds.is_some_and(|held| held == tag);
            if !unchanged {
                rotation.paint_and_present(tag);
                history.record(&frame_layers(tag));
            }
            // else: empty damage — neither paint nor present nor record.
        }
    }

    /// Documents why `present()` must NOT record on an empty-damage skip:
    /// recording without a presenting leaves `FrameHistory` one frame ahead
    /// of softbuffer's rotation, so later partial diffs compare against the
    /// wrong frame and leave stale content on screen.
    #[test]
    fn recording_on_skip_desyncs_the_history() {
        let mut rotation = Rotation::new();
        let mut history = FrameHistory::new();

        let mut desynced_at = None;
        for tag in [1u32, 2, 1, 2, 2, 3, 3, 3] {
            let (age, holds) = rotation.map_back();

            let reference = history.reference(age);
            if age > 0 {
                let expected = holds.expect("aged buffer must hold a frame");
                if reference.is_none_or(|layers| tag_of(layers) != expected) {
                    desynced_at = Some(tag);
                    break;
                }
            }

            let unchanged = age > 0 && holds.is_some_and(|held| held == tag);
            // The bug: record even when the present is skipped.
            history.record(&frame_layers(tag));
            if !unchanged {
                rotation.paint_and_present(tag);
            }
        }

        assert!(desynced_at.is_some(), "recording on skips must desync");
    }

    #[test]
    fn snap_outward_covers_every_touched_pixel() {
        let snapped = snap_outward(
            Rectangle::new(Point::new(177.5, 253.1), Size::new(125.0, 93.75)),
            1.0,
        );
        assert_eq!(
            snapped,
            Rectangle::new(Point::new(177.0, 253.0), Size::new(126.0, 94.0))
        );
        // At 1.25x the edges land on physical pixels 221 and 379.
        let snapped = snap_outward(
            Rectangle::new(Point::new(177.5, 0.0), Size::new(125.0, 8.0)),
            1.25,
        );
        assert_eq!(snapped.x * 1.25, 221.0);
        assert_eq!((snapped.x + snapped.width) * 1.25, 379.0);
    }

    #[test]
    fn damage_rects_identity_scale() {
        let rects = damage_rects(
            &[Rectangle::new(Point::ORIGIN, Size::new(10.0, 20.0))],
            1.0,
            Size::new(480, 600),
        );
        assert_rect(&rects, &[(0, 0, 10, 20)]);
    }

    #[test]
    fn damage_rects_round_outward_under_fractional_scale() {
        // 8.0 * 1.25 = 10 exactly; 4 logical px * 1.25 = 5 physical px.
        let rects = damage_rects(
            &[Rectangle::new(Point::new(8.0, 8.0), Size::new(4.0, 4.0))],
            1.25,
            Size::new(480, 600),
        );
        assert_rect(&rects, &[(10, 10, 5, 5)]);

        // Fractional logical origins expand to cover every touched pixel.
        let rects = damage_rects(
            &[Rectangle::new(Point::new(0.5, 0.5), Size::new(1.0, 1.0))],
            1.0,
            Size::new(480, 600),
        );
        assert_rect(&rects, &[(0, 0, 2, 2)]);
    }

    #[test]
    fn damage_rects_clamp_to_physical_bounds() {
        let rects = damage_rects(
            &[Rectangle::new(Point::ORIGIN, Size::new(1000.0, 50.0))],
            1.0,
            Size::new(480, 600),
        );
        assert_rect(&rects, &[(0, 0, 480, 50)]);
    }

    #[test]
    fn damage_rects_drop_out_of_bounds() {
        // Fully outside the buffer: nothing to present for this rect.
        let rects = damage_rects(
            &[Rectangle::new(
                Point::new(600.0, 0.0),
                Size::new(10.0, 10.0),
            )],
            1.0,
            Size::new(480, 600),
        );
        assert!(rects.is_empty());
    }

    #[test]
    fn damage_rects_clamp_negative_origin() {
        // Covers [-5,5)²: clamps to a 5×5 region at the origin.
        let rects = damage_rects(
            &[Rectangle::new(
                Point::new(-5.0, -5.0),
                Size::new(10.0, 10.0),
            )],
            1.0,
            Size::new(480, 600),
        );
        assert_rect(&rects, &[(0, 0, 5, 5)]);
    }
}

pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();

    let mut offscreen_buffer: Vec<u32> =
        vec![0; size.width as usize * size.height as usize];

    let mut clip_mask = tiny_skia::Mask::new(size.width, size.height)
        .expect("Create clip mask");

    renderer.draw(
        &mut tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut offscreen_buffer),
            size.width,
            size.height,
        )
        .expect("Create offscreen pixel map"),
        &mut clip_mask,
        viewport,
        &[Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ))],
        background_color,
    );

    offscreen_buffer.iter().fold(
        Vec::with_capacity(offscreen_buffer.len() * 4),
        |mut acc, pixel| {
            const A_MASK: u32 = 0xFF_00_00_00;
            const R_MASK: u32 = 0x00_FF_00_00;
            const G_MASK: u32 = 0x00_00_FF_00;
            const B_MASK: u32 = 0x00_00_00_FF;

            let a = ((A_MASK & pixel) >> 24) as u8;
            let r = ((R_MASK & pixel) >> 16) as u8;
            let g = ((G_MASK & pixel) >> 8) as u8;
            let b = (B_MASK & pixel) as u8;

            acc.extend([r, g, b, a]);
            acc
        },
    )
}
