// SPDX-License-Identifier: GPL-3.0-only

//! Rasterizes specimen text with the previewed font's own outlines, so a row
//! is never drawn in a substitute UI font.

use ab_glyph::{Font, PxScale, ScaleFont, point};

/// Single-channel ink coverage, row-major, `width * height` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
}

/// Blank margin around the ink so antialiasing is never clipped.
const PAD: f32 = 2.0;

/// Largest specimen bitmap side, in pixels. A sane font's widest row is the
/// wrap width plus one overlong word; its tallest is a few lines.
const MAX_SIDE_PX: f32 = 4096.0;
/// Largest specimen bitmap, in pixels (16 MiB of RGBA per ink colour).
const MAX_AREA_PX: f32 = 4.0 * 1024.0 * 1024.0;

/// Pixel scale for an em of `em_px` pixels. `ab_glyph`'s `PxScale` is the
/// ascent-to-descent height, so it is rescaled by the font's em size.
fn px_scale(font: &impl Font, em_px: f32) -> PxScale {
    match font.units_per_em() {
        Some(upem) if upem > 0.0 => PxScale::from(em_px * font.height_unscaled() / upem),
        _ => PxScale::from(em_px),
    }
}

/// Rasterize `text` with an `em_px`-pixel em, wrapping at spaces so no line
/// is wider than `max_width_px` (a single longer word stays on one line).
/// Characters the font lacks are drawn as the font's own `.notdef` glyph.
///
/// Fails when the font's metrics would need a bitmap beyond `MAX_SIDE_PX` or
/// `MAX_AREA_PX`. A glyph whose outline alone exceeds `MAX_AREA_PX` is left
/// undrawn, since rasterizing it allocates its whole bounding box.
pub fn rasterize(
    font: &impl Font,
    text: &str,
    em_px: f32,
    max_width_px: f32,
) -> Result<Coverage, String> {
    let scaled = font.as_scaled(px_scale(font, em_px));
    let line_height = scaled.ascent() - scaled.descent() + scaled.line_gap();

    let advance_of = |text: &str| -> f32 {
        let mut x = 0.0;
        let mut prev = None;
        for c in text.chars() {
            let id = scaled.glyph_id(c);
            if let Some(p) = prev {
                x += scaled.kern(p, id);
            }
            x += scaled.h_advance(id);
            prev = Some(id);
        }
        x
    };

    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match lines.last_mut() {
            Some(line) if advance_of(&format!("{line} {word}")) <= max_width_px => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }

    let width = lines
        .iter()
        .map(|l| advance_of(l))
        .fold(0.0, f32::max)
        .ceil()
        + 2.0 * PAD;
    let height = (line_height * lines.len() as f32).ceil() + 2.0 * PAD;
    if !(width.is_finite() && height.is_finite())
        || width > MAX_SIDE_PX
        || height > MAX_SIDE_PX
        || width * height > MAX_AREA_PX
    {
        return Err(format!(
            "font metrics need a {width}x{height} px specimen (limit {MAX_SIDE_PX} px a side)"
        ));
    }
    let (w, h) = (width as usize, height as usize);
    let mut alpha = vec![0u8; w * h];

    for (row, line) in lines.iter().enumerate() {
        let baseline = PAD + scaled.ascent() + row as f32 * line_height;
        let mut x = PAD;
        let mut prev = None;
        for c in line.chars() {
            let id = scaled.glyph_id(c);
            if let Some(p) = prev {
                x += scaled.kern(p, id);
            }
            let glyph = id.with_scale_and_position(scaled.scale(), point(x, baseline));
            if let Some(outlined) = font
                .outline_glyph(glyph)
                .filter(|o| o.px_bounds().width() * o.px_bounds().height() <= MAX_AREA_PX)
            {
                let b = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    let px = b.min.x as i32 + gx as i32;
                    let py = b.min.y as i32 + gy as i32;
                    if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                        let cell = &mut alpha[py as usize * w + px as usize];
                        *cell = (*cell).max((cov.clamp(0.0, 1.0) * 255.0).round() as u8);
                    }
                });
            }
            x += scaled.h_advance(id);
            prev = Some(id);
        }
    }
    Ok(Coverage {
        width: w as u32,
        height: h as u32,
        alpha,
    })
}

impl Coverage {
    /// Tight box around nonzero pixels as (min_x, min_y, max_x_exclusive,
    /// max_y_exclusive); `None` for a blank bitmap.
    pub fn ink_bounds(&self) -> Option<(u32, u32, u32, u32)> {
        let mut bounds: Option<(u32, u32, u32, u32)> = None;
        for y in 0..self.height {
            for x in 0..self.width {
                if self.alpha[(y * self.width + x) as usize] > 0 {
                    bounds = Some(match bounds {
                        None => (x, y, x + 1, y + 1),
                        Some((x0, y0, x1, y1)) => {
                            (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1))
                        }
                    });
                }
            }
        }
        bounds
    }

    /// RGBA pixels with a solid `ink` colour and the coverage as alpha.
    pub fn to_rgba(&self, ink: [u8; 3]) -> Vec<u8> {
        self.alpha
            .iter()
            .flat_map(|&a| [ink[0], ink[1], ink[2], a])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ab_glyph::{FontRef, GlyphId};

    fn load(name: &str) -> Vec<u8> {
        std::fs::read(format!("assets/{name}"))
            .unwrap_or_else(|e| panic!("fixture assets/{name} missing: {e}"))
    }

    const SAMPLE: &str = "Hamburgefonts 0123";

    #[test]
    fn different_fonts_draw_different_pixels() {
        let sans_bytes = load("test-font-subset.ttf");
        let mono_bytes = load("test-font-mono-subset.ttf");
        let sans = FontRef::try_from_slice(&sans_bytes).unwrap();
        let mono = FontRef::try_from_slice(&mono_bytes).unwrap();
        let a = rasterize(&sans, SAMPLE, 24.0, 10_000.0).unwrap();
        let b = rasterize(&mono, SAMPLE, 24.0, 10_000.0).unwrap();
        assert_ne!((a.width, &a.alpha), (b.width, &b.alpha));
        // The mono face has equal advances, so its width is predictable from
        // the font's own metrics: 18 chars × advance × em scale + padding.
        let adv = mono.h_advance_unscaled(mono.glyph_id('H'));
        let upem = mono.units_per_em().unwrap();
        let expected = (SAMPLE.chars().count() as f32 * adv * 24.0 / upem).ceil() + 2.0 * PAD;
        assert!(
            (b.width as f32 - expected).abs() <= 1.0,
            "width {} vs {expected}",
            b.width
        );
    }

    #[test]
    fn ink_bounds_match_the_fonts_glyph_bounds() {
        for name in ["test-font-subset.ttf", "test-font-mono-subset.ttf"] {
            let bytes = load(name);
            let font = FontRef::try_from_slice(&bytes).unwrap();
            let upem = font.units_per_em().unwrap();
            for ch in ['H', 'g', 'x'] {
                for em in [16.0f32, 48.0, 96.0] {
                    let cov = rasterize(&font, &ch.to_string(), em, 10_000.0).unwrap();
                    let (x0, y0, x1, y1) = cov.ink_bounds().expect("glyph has ink");
                    // Expected size straight from the glyph outline in font units.
                    let b = font.outline(font.glyph_id(ch)).unwrap().bounds;
                    let want_w = (b.max.x - b.min.x) * em / upem;
                    // ab_glyph outline bounds are y-down, so the height is negative.
                    let want_h = (b.max.y - b.min.y).abs() * em / upem;
                    let (got_w, got_h) = ((x1 - x0) as f32, (y1 - y0) as f32);
                    assert!(
                        (got_w - want_w).abs() <= 2.0 && (got_h - want_h).abs() <= 2.0,
                        "{name} {ch} @{em}: ink {got_w}x{got_h}, font says {want_w}x{want_h}"
                    );
                }
            }
        }
    }

    #[test]
    fn baseline_sits_where_the_font_puts_it() {
        let bytes = load("test-font-subset.ttf");
        let font = FontRef::try_from_slice(&bytes).unwrap();
        let em = 64.0;
        let cov = rasterize(&font, "H", em, 10_000.0).unwrap();
        let (_, _, _, bottom) = cov.ink_bounds().unwrap();
        // 'H' sits on the baseline: its bottom edge is ascent below the top pad.
        let scaled = font.as_scaled(px_scale(&font, em));
        let want = PAD + scaled.ascent();
        assert!(
            (bottom as f32 - want).abs() <= 1.5,
            "bottom {bottom} vs {want}"
        );
    }

    #[test]
    fn missing_glyph_is_the_fonts_notdef_not_a_substitute() {
        let bytes = load("test-font-subset.ttf");
        let font = FontRef::try_from_slice(&bytes).unwrap();
        // U+4E2D is not in the ASCII subset.
        let missing = rasterize(&font, "\u{4e2d}", 48.0, 10_000.0).unwrap();
        let notdef_id = GlyphId(0);
        let b = font.outline(notdef_id).map(|o| o.bounds);
        match b {
            Some(b) => {
                let ink = missing.ink_bounds().expect(".notdef box has ink");
                let upem = font.units_per_em().unwrap();
                let want_w = (b.max.x - b.min.x) * 48.0 / upem;
                assert!(((ink.2 - ink.0) as f32 - want_w).abs() <= 2.0);
            }
            None => assert!(missing.ink_bounds().is_none()),
        }
    }

    #[test]
    fn wraps_long_text_at_spaces() {
        let bytes = load("test-font-subset.ttf");
        let font = FontRef::try_from_slice(&bytes).unwrap();
        let text = "The quick brown fox jumps over the lazy dog";
        let one = rasterize(&font, text, 16.0, 10_000.0).unwrap();
        let wrapped = rasterize(&font, text, 16.0, 150.0).unwrap();
        assert!(wrapped.width as f32 <= 150.0 + 2.0 * PAD);
        assert!(wrapped.height > one.height);
    }

    #[test]
    fn coverage_converts_to_rgba_with_alpha() {
        let c = Coverage {
            width: 2,
            height: 1,
            alpha: vec![0, 200],
        };
        assert_eq!(c.to_rgba([1, 2, 3]), vec![1, 2, 3, 0, 1, 2, 3, 200]);
    }
}
