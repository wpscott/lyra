//! Software rasteriser for lyric scenes.
//!
//! Everything here is CPU-side: `lyra-scene` produces draw commands, this crate
//! turns them into premultiplied BGRA pixels, and `png` writes those pixels out
//! so a frame can be inspected without a window. The same buffer is what a
//! layered window uploads, so what the tests check is what ships.
//!
//! Text is shaped per character with `ab_glyph` against a system font. Glyph
//! coverage is cached by character and quantised size, which is enough for an
//! overlay that draws tens of glyphs per frame; a GPU backend would replace this
//! with an atlas texture but keep the same metrics.

#![deny(unsafe_code)]

pub mod artwork;
pub mod fonts;

#[cfg(windows)]
pub mod window;

pub mod png;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use ab_glyph::{Font, FontVec, Glyph, PxScale, ScaleFont};
use lyra_scene::{Cmd, Color, Gradient, Layer, Rect, Scene, TextMetrics, Wipe};

pub mod spectrum;

/// A loaded font plus the face index inside a collection.
pub struct FontSource {
    pub path: String,
    pub index: u32,
}

impl FontSource {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            index: 0,
        }
    }

    /// Load a family by name, e.g. `Segoe UI` or `Microsoft YaHei`.
    pub fn named(family: &str) -> Option<Self> {
        Self::styled(family, false, false)
    }

    /// Load a family in a given style, falling back to the closest face the
    /// family ships.
    pub fn styled(family: &str, bold: bool, italic: bool) -> Option<Self> {
        fonts::resolve_style(family, bold, italic).map(|path| Self {
            path: path.to_string_lossy().into_owned(),
            index: 0,
        })
    }

    /// First font from a candidate list that exists on this machine.
    pub fn system() -> Option<Self> {
        const CANDIDATES: &[(&str, u32)] = &[
            (r"C:\Windows\Fonts\msyh.ttc", 0),
            (r"C:\Windows\Fonts\simhei.ttf", 0),
            (r"C:\Windows\Fonts\Deng.ttf", 0),
            (r"C:\Windows\Fonts\segoeui.ttf", 0),
            (r"C:\Windows\Fonts\arial.ttf", 0),
        ];
        for (path, index) in CANDIDATES {
            if Path::new(path).exists() {
                return Some(Self {
                    path: (*path).to_string(),
                    index: *index,
                });
            }
        }
        None
    }
}

/// A character rasterised to 8-bit coverage, positioned relative to the pen.
#[derive(Debug, Clone)]
pub struct GlyphMask {
    pub width: u32,
    pub height: u32,
    /// Horizontal offset from the pen position.
    pub left: i32,
    /// Vertical offset from the baseline.
    pub top: i32,
    pub coverage: Vec<u8>,
}

impl GlyphMask {
    fn sample(&self, x: u32, y: u32) -> u8 {
        self.coverage[(y * self.width + x) as usize]
    }
}

/// Premultiplied BGRA surface.
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        Self {
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;
        self.pixels = vec![0; (width * height * 4) as usize];
    }

    pub fn clear(&mut self) {
        self.pixels.fill(0);
    }

    /// Blend one pixel with a straight-alpha colour and a coverage factor.
    #[inline]
    fn blend(&mut self, x: i32, y: i32, color: Color, coverage: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let alpha = (color.a * coverage).clamp(0.0, 1.0);
        if alpha <= 0.0 {
            return;
        }
        let inv = 1.0 - alpha;
        let idx = ((y as u32 * self.width + x as u32) * 4) as usize;
        let p = &mut self.pixels[idx..idx + 4];
        // Scene colours are 0..1; the surface is 8-bit.
        p[0] = ((color.b * 255.0 * alpha + p[0] as f32 * inv).clamp(0.0, 255.0)) as u8;
        p[1] = ((color.g * 255.0 * alpha + p[1] as f32 * inv).clamp(0.0, 255.0)) as u8;
        p[2] = ((color.r * 255.0 * alpha + p[2] as f32 * inv).clamp(0.0, 255.0)) as u8;
        p[3] = ((alpha * 255.0 + p[3] as f32 * inv).clamp(0.0, 255.0)) as u8;
    }

    /// Draw a sprite, scaled to `rect`, with its alpha multiplied by `opacity`.
    ///
    /// Bilinear sampling costs little for the handful of sprites a style uses
    /// and avoids the jaggies a nearest-neighbour scale gives a 96 px rose at
    /// 4K. A zero width or height means "the image's own size".
    pub fn blit_sprite(&mut self, sprite: &artwork::Artwork, rect: Rect, opacity: f32) {
        if opacity <= 0.0 || sprite.is_empty() {
            return;
        }
        let width = if rect.w > 0.0 {
            rect.w.round() as i32
        } else {
            sprite.width as i32
        };
        let height = if rect.h > 0.0 {
            rect.h.round() as i32
        } else {
            sprite.height as i32
        };
        if width <= 0 || height <= 0 {
            return;
        }
        let x0 = rect.x.round() as i32;
        let y0 = rect.y.round() as i32;
        for dy in 0..height {
            let py = y0 + dy;
            if py < 0 || py >= self.height as i32 {
                continue;
            }
            let v = (dy as f32 + 0.5) / height as f32;
            let sy = (v * sprite.height as f32).clamp(0.0, sprite.height as f32 - 1.0);
            for dx in 0..width {
                let px = x0 + dx;
                if px < 0 || px >= self.width as i32 {
                    continue;
                }
                let u = (dx as f32 + 0.5) / width as f32;
                let sx = (u * sprite.width as f32).clamp(0.0, sprite.width as f32 - 1.0);
                let texel = sample_bilinear(sprite, sx, sy);
                let alpha = texel[3] * opacity;
                if alpha <= 0.002 {
                    continue;
                }
                let color = Color::rgba(texel[0], texel[1], texel[2], alpha);
                self.blend(px, py, color, 1.0);
            }
        }
    }
    /// Fill the band between two rounded rectangles: the border of a panel.
    fn fill_ring(
        &mut self,
        outer: Rect,
        outer_radius: f32,
        inner: Rect,
        inner_radius: f32,
        color: Color,
    ) {
        if color.a <= 0.0 {
            return;
        }
        let y0 = (outer.y.floor().max(0.0)) as i32;
        let y1 = (outer.bottom().ceil()).min(self.height as f32) as i32;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let (left, right) = rounded_span(outer, outer_radius, py);
            if right <= left {
                continue;
            }
            let inside_inner = py >= inner.y && py < inner.bottom();
            if !inside_inner {
                self.fill_span(y, left, right, color);
                continue;
            }
            let (inner_left, inner_right) = rounded_span(inner, inner_radius, py);
            self.fill_span(y, left, inner_left, color);
            self.fill_span(y, inner_right, right, color);
        }
    }
    /// Fill a rectangle with rounded corners, antialiased by coverage.
    ///
    /// The radius is clamped to half the shorter side, so a radius larger than
    /// the box degrades to a stadium rather than drawing nonsense.
    pub fn fill_round_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        if color.a <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let radius = radius.max(0.0).min(rect.w.min(rect.h) * 0.5);
        if radius <= 0.5 {
            self.fill_rect(rect, color);
            return;
        }
        let y0 = (rect.y.floor().max(0.0)) as i32;
        let y1 = (rect.bottom().ceil()).min(self.height as f32) as i32;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let dy = if py < rect.y + radius {
                rect.y + radius - py
            } else if py > rect.bottom() - radius {
                py - (rect.bottom() - radius)
            } else {
                0.0
            };
            let inset = if dy > 0.0 {
                radius - (radius * radius - dy * dy).max(0.0).sqrt()
            } else {
                0.0
            };
            let left = rect.x + inset;
            let right = rect.right() - inset;
            self.fill_span(y, left, right, color);
        }
    }

    /// A rounded panel: the border colour under the fill.
    ///
    /// Filling the outer shape and then the inset shape keeps the border
    /// uniform through the corners and stays correct for a translucent fill,
    /// which a "clear the middle" approach would not.
    pub fn panel(&mut self, rect: Rect, radius: f32, fill: Color, border: Color, border_px: f32) {
        let border_px = border_px.max(0.0).min(rect.w.min(rect.h) * 0.5);
        if border_px > 0.0 && border.a > 0.0 {
            // Only the band between the two shapes takes the border colour: an
            // outer fill followed by an inner fill would blend every pixel twice,
            // which at 4K is most of the frame's cost.
            let inner = Rect::new(
                rect.x + border_px,
                rect.y + border_px,
                rect.w - border_px * 2.0,
                rect.h - border_px * 2.0,
            );
            self.fill_ring(rect, radius, inner, (radius - border_px).max(0.0), border);
            self.fill_round_rect(inner, (radius - border_px).max(0.0), fill);
        } else {
            self.fill_round_rect(rect, radius, fill);
        }
    }
    /// One horizontal run of a rounded shape: a bulk fill between two blended
    /// edge pixels.
    ///
    /// Per-pixel blending across a 4K panel costs eight million float
    /// conversions; the interior of a span is one colour, so it takes the same
    /// integer path `fill_rect` uses and only the fractional ends blend.
    fn fill_span(&mut self, y: i32, left: f32, right: f32, color: Color) {
        if y < 0 || y >= self.height as i32 || right <= left {
            return;
        }
        let first = left.floor().max(0.0) as i32;
        let last = (right.ceil()).min(self.width as f32) as i32;
        if last <= first {
            return;
        }
        // Pixels whose whole span lies inside the run.
        let solid_start = (left.ceil() as i32).max(first);
        let solid_end = (right.floor() as i32).min(last);
        if solid_end > solid_start {
            self.blend_row(y, solid_start, solid_end, color);
        }
        // The fractional ends: at most two pixels per row.
        for x in first..last {
            if x >= solid_start && x < solid_end {
                continue;
            }
            let px_left = (x as f32).max(left);
            let px_right = ((x + 1) as f32).min(right);
            let coverage = (px_right - px_left).clamp(0.0, 1.0);
            if coverage > 0.0 {
                self.blend(x, y, color, coverage);
            }
        }
    }
    /// Blend a constant colour over whole pixels of one row.
    fn blend_row(&mut self, y: i32, x0: i32, x1: i32, color: Color) {
        let x0 = x0.max(0);
        let x1 = x1.min(self.width as i32);
        if x1 <= x0 {
            return;
        }
        let alpha = (color.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        if alpha == 0 {
            return;
        }
        let src = [
            (color.b.clamp(0.0, 1.0) * 255.0 + 0.5) as u32,
            (color.g.clamp(0.0, 1.0) * 255.0 + 0.5) as u32,
            (color.r.clamp(0.0, 1.0) * 255.0 + 0.5) as u32,
        ];
        let stride = self.width as usize;
        let start = (y as usize * stride + x0 as usize) * 4;
        let end = (y as usize * stride + x1 as usize) * 4;
        let row = &mut self.pixels[start..end];
        if alpha >= 255 {
            for px in row.chunks_exact_mut(4) {
                px[0] = src[0] as u8;
                px[1] = src[1] as u8;
                px[2] = src[2] as u8;
                px[3] = 255;
            }
        } else {
            let inv = 255 - alpha;
            for px in row.chunks_exact_mut(4) {
                for channel in 0..3 {
                    px[channel] = ((src[channel] * alpha + px[channel] as u32 * inv) / 255) as u8;
                }
                px[3] = ((alpha * 255 + px[3] as u32 * inv) / 255).min(255) as u8;
            }
        }
    }
    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        if color.a <= 0.0 {
            return;
        }
        let x0 = rect.x.floor().max(0.0) as i32;
        let y0 = rect.y.floor().max(0.0) as i32;
        let x1 = (rect.right().ceil() as i32).min(self.width as i32);
        let y1 = (rect.bottom().ceil() as i32).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        // `fill_rect` computes the colour once per rect: a full-canvas fill at
        // 4K is eight million pixels, so per-pixel float work costs more than the
        // rest of the frame put together.
        let alpha = (color.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let src = [
            (color.b.clamp(0.0, 1.0) * 255.0 + 0.5) as u32,
            (color.g.clamp(0.0, 1.0) * 255.0 + 0.5) as u32,
            (color.r.clamp(0.0, 1.0) * 255.0 + 0.5) as u32,
        ];
        let stride = self.width as usize;

        for y in y0..y1 {
            let start = (y as usize * stride + x0 as usize) * 4;
            let end = (y as usize * stride + x1 as usize) * 4;
            let row = &mut self.pixels[start..end];
            if alpha >= 255 {
                for px in row.chunks_exact_mut(4) {
                    px[0] = src[0] as u8;
                    px[1] = src[1] as u8;
                    px[2] = src[2] as u8;
                    px[3] = 255;
                }
            } else {
                let inv = 255 - alpha;
                for px in row.chunks_exact_mut(4) {
                    for channel in 0..3 {
                        px[channel] =
                            ((src[channel] * alpha + px[channel] as u32 * inv) / 255) as u8;
                    }
                    px[3] = ((alpha * 255 + px[3] as u32 * inv) / 255).min(255) as u8;
                }
            }
        }
    }

    /// Fill a rect over an empty (transparent) canvas.
    ///
    /// Blending a colour onto transparent black only needs the premultiplied
    /// value, so this is a constant write rather than a read-modify-write. It
    /// covers the common first command: a full-frame panel behind the text.
    pub fn fill_over_empty(&mut self, rect: Rect, color: Color) {
        if color.a <= 0.0 {
            return;
        }
        let x0 = rect.x.floor().max(0.0) as i32;
        let y0 = rect.y.floor().max(0.0) as i32;
        let x1 = (rect.right().ceil() as i32).min(self.width as i32);
        let y1 = (rect.bottom().ceil() as i32).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let alpha = (color.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let pixel = [
            (color.b.clamp(0.0, 1.0) * alpha as f32 + 0.5) as u8,
            (color.g.clamp(0.0, 1.0) * alpha as f32 + 0.5) as u8,
            (color.r.clamp(0.0, 1.0) * alpha as f32 + 0.5) as u8,
            alpha as u8,
        ];
        let stride = self.width as usize;

        for y in y0..y1 {
            let start = (y as usize * stride + x0 as usize) * 4;
            let end = (y as usize * stride + x1 as usize) * 4;
            for px in self.pixels[start..end].chunks_exact_mut(4) {
                px.copy_from_slice(&pixel);
            }
        }
    }

    pub fn blit(&mut self, mask: &GlyphMask, pen_x: f32, baseline_y: f32, color: Color) {
        self.blit_wipe(mask, pen_x, baseline_y, color, None);
    }

    /// Draw a mask with a colour ramp, and the wipe on top when it is present.
    ///
    /// The ramp is sampled per pixel from the line's span, so a glyph on the
    /// left of the line is not the same colour as the same glyph on the right.
    pub fn blit_gradient(
        &mut self,
        mask: &GlyphMask,
        pen_x: f32,
        baseline_y: f32,
        color: Color,
        gradient: Gradient,
        wipe: Option<&Wipe>,
    ) {
        let origin_x = pen_x.round() as i32 + mask.left;
        let origin_y = baseline_y.round() as i32 + mask.top;
        for gy in 0..mask.height {
            for gx in 0..mask.width {
                let coverage = mask.sample(gx, gy) as f32 / 255.0;
                if coverage <= 0.0 {
                    continue;
                }
                let x = (origin_x + gx as i32) as f32 + 0.5;
                // The ramp is the sung colour: the elapsed part of the line wears
                // the gradient, the rest keeps the unsung colour it was given.
                let base = color;
                let sung = gradient.at(x);
                let left = origin_x as f32;
                let right = (origin_x + mask.width as i32) as f32;
                let pixel = match wipe {
                    None => base,
                    Some(wipe) if left > wipe.x + wipe.feather * 0.5 => base,
                    Some(wipe) if right < wipe.x - wipe.feather * 0.5 => sung,
                    Some(wipe) => {
                        let edge = wipe.feather.max(0.0);
                        let t = if edge <= 0.0 {
                            if x >= wipe.x {
                                1.0
                            } else {
                                0.0
                            }
                        } else {
                            ((x - (wipe.x - edge * 0.5)) / edge).clamp(0.0, 1.0)
                        };
                        let t = t * t * (3.0 - 2.0 * t);
                        Color::lerp(sung, base, t)
                    }
                };
                self.blend(origin_x + gx as i32, origin_y + gy as i32, pixel, coverage);
            }
        }
    }
    /// Draw a mask, blending from `color` to the wipe colour across the
    /// boundary. `None` draws a flat glyph.
    pub fn blit_wipe(
        &mut self,
        mask: &GlyphMask,
        pen_x: f32,
        baseline_y: f32,
        color: Color,
        wipe: Option<&Wipe>,
    ) {
        let origin_x = pen_x.round() as i32 + mask.left;
        let origin_y = baseline_y.round() as i32 + mask.top;
        for gy in 0..mask.height {
            for gx in 0..mask.width {
                let coverage = mask.sample(gx, gy) as f32 / 255.0;
                if coverage <= 0.0 {
                    continue;
                }
                // Glyphs wholly on one side of the band take the flat path.
                let left = origin_x as f32;
                let right = (origin_x + mask.width as i32) as f32;
                // The elapsed part of the line is the sung colour, so everything
                // left of the boundary is sung and everything right of it is not.
                let pixel = match wipe {
                    None => color,
                    Some(wipe) if left > wipe.x + wipe.feather * 0.5 => color,
                    Some(wipe) if right < wipe.x - wipe.feather * 0.5 => wipe.sung,
                    Some(wipe) => {
                        let x = (origin_x + gx as i32) as f32 + 0.5;
                        let edge = wipe.feather.max(0.0);
                        let t = if edge <= 0.0 {
                            if x >= wipe.x {
                                1.0
                            } else {
                                0.0
                            }
                        } else {
                            ((x - (wipe.x - edge * 0.5)) / edge).clamp(0.0, 1.0)
                        };
                        // Smoothstep keeps the leading and trailing edges soft.
                        let t = t * t * (3.0 - 2.0 * t);
                        Color::lerp(wipe.sung, color, t)
                    }
                };
                self.blend(origin_x + gx as i32, origin_y + gy as i32, pixel, coverage);
            }
        }
    }

    /// Copy the surface into an RGBA buffer, the byte order PNG wants.
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len());
        for px in self.pixels.chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
        out
    }

    /// Number of pixels with any coverage, used by tests.
    pub fn covered_pixels(&self) -> usize {
        self.pixels.chunks_exact(4).filter(|p| p[3] > 0).count()
    }
}

/// Font metrics that match what the rasteriser will draw.
pub struct FontMetrics {
    font: Arc<FontVec>,
}

impl FontMetrics {
    pub fn new(font: Arc<FontVec>) -> Self {
        Self { font }
    }

    pub fn font(&self) -> &FontVec {
        &self.font
    }
}

impl TextMetrics for FontMetrics {
    fn advance_px(&self, ch: char, size_px: f32) -> f32 {
        let scaled = self.font.as_scaled(PxScale::from(size_px));
        let advance = scaled.h_advance(self.font.glyph_id(ch));
        if advance.is_finite() && advance > 0.0 {
            advance
        } else {
            size_px * 0.5
        }
    }

    fn line_height_px(&self, size_px: f32) -> f32 {
        let scaled = self.font.as_scaled(PxScale::from(size_px));
        let height = scaled.ascent() - scaled.descent() + scaled.line_gap();
        height.max(size_px * 1.1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MaskKey {
    ch: char,
    /// Size in quarter pixels, so float jitter does not thrash the cache.
    quarter_px: u32,
    /// Stroke width in quarter pixels; zero means the plain mask.
    stroke_quarter_px: u32,
}

/// Rasterises scenes into a reusable canvas.
pub struct Renderer {
    font: Arc<FontVec>,
    masks: HashMap<MaskKey, Option<GlyphMask>>,
    sprites: Vec<Option<artwork::Artwork>>,
    canvas: Canvas,
    artwork: Option<artwork::Artwork>,
    /// Composed backdrop, valid for `backdrop_key`.
    backdrop: Option<Vec<u8>>,
    backdrop_key: Option<BackdropKey>,
    artwork_generation: u64,
    backdrop_margin: u32,
    backdrop_width: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct BackdropKey {
    generation: u64,
    width: u32,
    height: u32,
    blur: f32,
    scrim: f32,
}

impl Renderer {
    pub fn new(width: u32, height: u32, source: &FontSource) -> Result<Self, String> {
        let data = std::fs::read(&source.path)
            .map_err(|e| format!("cannot read font {}: {e}", source.path))?;
        let font = FontVec::try_from_vec_and_index(data, source.index)
            .map_err(|e| format!("cannot parse font {}: {e}", source.path))?;
        Ok(Self {
            font: Arc::new(font),
            masks: HashMap::new(),
            sprites: Vec::new(),
            canvas: Canvas::new(width, height),
            artwork: None,
            backdrop: None,
            backdrop_key: None,
            artwork_generation: 0,
            backdrop_margin: 0,
            backdrop_width: 0,
        })
    }

    pub fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    pub fn metrics(&self) -> FontMetrics {
        FontMetrics::new(Arc::clone(&self.font))
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.canvas.resize(width, height);
        self.backdrop_key = None;
    }

    /// Replace the album art. Passing `None` or undecodable bytes clears it.
    ///
    /// Returns whether the artwork was accepted, so callers can log a decode
    /// failure instead of silently showing a blank backdrop.
    pub fn set_artwork(&mut self, bytes: Option<&[u8]>) -> bool {
        self.artwork = bytes.and_then(artwork::decode);
        self.artwork_generation = self.artwork_generation.wrapping_add(1);
        self.backdrop_key = None;
        self.artwork.is_some()
    }

    pub fn has_artwork(&self) -> bool {
        self.artwork.is_some()
    }

    /// A text-safe colour taken from the artwork, for callers that want the
    /// lyrics to match the cover.
    pub fn accent(&self) -> Option<Color> {
        self.artwork.as_ref().and_then(artwork::accent)
    }

    fn ensure_backdrop(&mut self, width: u32, height: u32, blur: f32, scrim: f32) {
        let key = BackdropKey {
            generation: self.artwork_generation,
            width,
            height,
            blur,
            scrim,
        };
        if self.backdrop_key == Some(key) && self.backdrop.is_some() {
            return;
        }
        // Overscan: the drift moves the visible window inside this margin.
        let margin = (width / 20).clamp(8, 200);
        self.backdrop_margin = margin;
        self.backdrop_width = width + margin * 2;
        self.backdrop = self
            .artwork
            .as_ref()
            .map(|art| artwork::compose(art, width + margin * 2, height + margin * 2, blur, scrim));
        self.backdrop_key = Some(key);
    }

    /// Offset of the visible window inside the backdrop, as a slow drift.
    fn backdrop_offset(&self, time_ms: i64) -> (u32, u32) {
        let t = time_ms as f32 / 1000.0;
        let margin = self.backdrop_margin as f32;
        let x = margin * (1.0 + (t * 0.075).sin());
        let y = margin * (1.0 + (t * 0.051).cos());
        (x.round() as u32, y.round() as u32)
    }

    #[cfg(test)]
    fn mask(&mut self, ch: char, size_px: f32) -> Option<&GlyphMask> {
        let key = mask_key(ch, size_px, 0.0);
        self.masks
            .entry(key)
            .or_insert_with(|| rasterise(&self.font, ch, size_px))
            .as_ref()
    }

    /// Load a sprite into `slot`, decoding PNG or JPEG bytes.
    ///
    /// A style package resolves its `decorations` to slot indexes; the renderer
    /// only knows pixels. Returns false when the bytes do not decode, so a bad
    /// image costs a warning rather than a frame.
    pub fn set_sprite(&mut self, slot: usize, bytes: &[u8]) -> bool {
        let Some(decoded) = artwork::decode(bytes) else {
            return false;
        };
        if self.sprites.len() <= slot {
            self.sprites.resize_with(slot + 1, || None);
        }
        self.sprites[slot] = Some(decoded);
        true
    }

    /// Drop every sprite, which is what a style reload does before re-adding.
    pub fn clear_sprites(&mut self) {
        self.sprites.clear();
    }
    /// Draw a scene into the canvas and return the premultiplied BGRA buffer.
    pub fn render(&mut self, scene: &Scene) -> &[u8] {
        if self.canvas.width != scene.width || self.canvas.height != scene.height {
            self.canvas.resize(scene.width, scene.height);
            self.backdrop_key = None;
        }

        // Compose before the canvas is borrowed.
        for cmd in &scene.cmds {
            if let Cmd::Backdrop { blur, scrim, .. } = cmd {
                self.ensure_backdrop(scene.width, scene.height, *blur, *scrim);
                break;
            }
        }

        // Destructure so the glyph cache, the backdrop and the canvas can be
        // borrowed at the same time; going through `self` twice does not compile.
        let (drift_x, drift_y) = self.backdrop_offset(scene.time_ms);
        let backdrop_width = self.backdrop_width;
        let Renderer {
            font,
            masks,
            canvas,
            backdrop,
            ..
        } = self;
        canvas.clear();

        // The renderer writes pixels directly while the canvas is still empty,
        // which is what makes a full-frame panel cheap at 4K.
        let mut touched = false;
        let sprites = std::mem::take(&mut self.sprites);
        for cmd in &scene.cmds {
            match cmd {
                Cmd::Backdrop { opacity, .. } => {
                    if let Some(background) = backdrop.as_ref() {
                        artwork::blit_window(
                            canvas,
                            background,
                            backdrop_width,
                            drift_x,
                            drift_y,
                            *opacity,
                        );
                        touched = true;
                    }
                }
                Cmd::Rect { rect, color } => {
                    if touched {
                        canvas.fill_rect(*rect, *color);
                    } else {
                        canvas.fill_over_empty(*rect, *color);
                    }
                    touched = true;
                }
                Cmd::Sprite {
                    rect,
                    image,
                    opacity,
                } => {
                    if let Some(sprite) = sprites.get(*image).and_then(|s| s.as_ref()) {
                        canvas.blit_sprite(sprite, *rect, *opacity);
                        touched = true;
                    }
                }
                Cmd::Panel {
                    rect,
                    radius,
                    fill,
                    border,
                    border_px,
                } => {
                    // Blending over zeroed pixels gives the same result as the
                    // empty-canvas fast path, and a panel has curved edges that
                    // the fast path cannot express.
                    canvas.panel(*rect, *radius, *fill, *border, *border_px);
                    touched = true;
                }
                Cmd::Glyph {
                    rect,
                    ch,
                    color,
                    layer,
                    size_px,
                    wipe,
                    stroke_px,
                    gradient,
                } => {
                    if *layer == Layer::Shadow && color.a <= 0.0 {
                        continue;
                    }
                    let baseline = rect.y + font.as_scaled(PxScale::from(*size_px)).ascent();
                    let stroke = stroke_px.max(0.0);
                    let key = mask_key(*ch, *size_px, stroke);
                    let mask = masks.entry(key).or_insert_with(|| {
                        let base = rasterise(font, *ch, *size_px);
                        if stroke > 0.0 {
                            base.and_then(|mask| dilate(&mask, stroke))
                        } else {
                            base
                        }
                    });
                    if let Some(mask) = mask.as_ref() {
                        match gradient {
                            Some(gradient) => canvas.blit_gradient(
                                mask,
                                rect.x,
                                baseline,
                                *color,
                                *gradient,
                                wipe.as_ref(),
                            ),
                            None => canvas.blit_wipe(mask, rect.x, baseline, *color, wipe.as_ref()),
                        }
                    }
                }
            }
        }

        self.sprites = sprites;
        &canvas.pixels
    }
}

/// Where a rounded rectangle's surface starts and ends on scanline `py`.
fn rounded_span(rect: Rect, radius: f32, py: f32) -> (f32, f32) {
    let radius = radius.max(0.0).min(rect.w.min(rect.h) * 0.5);
    let inset = if radius <= 0.5 {
        0.0
    } else {
        let dy = if py < rect.y + radius {
            rect.y + radius - py
        } else if py > rect.bottom() - radius {
            py - (rect.bottom() - radius)
        } else {
            0.0
        };
        if dy > 0.0 {
            radius - (radius * radius - dy * dy).max(0.0).sqrt()
        } else {
            0.0
        }
    };
    (rect.x + inset, rect.right() - inset)
}
/// Bilinear sample of an RGBA image at fractional `(x, y)`, in `0.0..=1.0` channels.
fn sample_bilinear(sprite: &artwork::Artwork, x: f32, y: f32) -> [f32; 4] {
    let x0 = x.floor().max(0.0) as u32;
    let y0 = y.floor().max(0.0) as u32;
    let x1 = (x0 + 1).min(sprite.width.saturating_sub(1));
    let y1 = (y0 + 1).min(sprite.height.saturating_sub(1));
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let texel = |tx: u32, ty: u32| -> [f32; 4] {
        let index = ((ty * sprite.width + tx) * 4) as usize;
        [
            sprite.rgba[index] as f32 / 255.0,
            sprite.rgba[index + 1] as f32 / 255.0,
            sprite.rgba[index + 2] as f32 / 255.0,
            sprite.rgba[index + 3] as f32 / 255.0,
        ]
    };
    let a = texel(x0, y0);
    let b = texel(x1, y0);
    let c = texel(x0, y1);
    let d = texel(x1, y1);
    let mix = |p: f32, q: f32| p + (q - p) * fx;
    [
        mix(a[0], b[0]) * (1.0 - fy) + mix(c[0], d[0]) * fy,
        mix(a[1], b[1]) * (1.0 - fy) + mix(c[1], d[1]) * fy,
        mix(a[2], b[2]) * (1.0 - fy) + mix(c[2], d[2]) * fy,
        mix(a[3], b[3]) * (1.0 - fy) + mix(c[3], d[3]) * fy,
    ]
}
fn mask_key(ch: char, size_px: f32, stroke_px: f32) -> MaskKey {
    MaskKey {
        ch,
        quarter_px: (size_px * 4.0).round().max(4.0) as u32,
        stroke_quarter_px: (stroke_px * 4.0).round().max(0.0) as u32,
    }
}

/// Grow a glyph mask by `radius` pixels, so one blit draws a stroke.
///
/// A separable max filter: horizontal then vertical, each a sliding window, so
/// the cost is linear in the mask and paid once per cached glyph rather than
/// once per frame.
fn dilate(mask: &GlyphMask, radius: f32) -> Option<GlyphMask> {
    let radius = radius.round().max(1.0) as i32;
    let width = mask.width as i32;
    let height = mask.height as i32;
    let mut horizontal = vec![0u8; mask.coverage.len()];
    for y in 0..height {
        for x in 0..width {
            let mut best = 0u8;
            let from = (x - radius).max(0);
            let to = (x + radius).min(width - 1);
            for sx in from..=to {
                best = best.max(mask.coverage[(y * width + sx) as usize]);
            }
            horizontal[(y * width + x) as usize] = best;
        }
    }
    let mut coverage = vec![0u8; mask.coverage.len()];
    for y in 0..height {
        for x in 0..width {
            let mut best = 0u8;
            let from = (y - radius).max(0);
            let to = (y + radius).min(height - 1);
            for sy in from..=to {
                best = best.max(horizontal[(sy * width + x) as usize]);
            }
            coverage[(y * width + x) as usize] = best;
        }
    }
    Some(GlyphMask {
        width: width as u32 + radius as u32 * 2,
        height: height as u32 + radius as u32 * 2,
        left: mask.left - radius,
        top: mask.top - radius,
        coverage: {
            // The dilated mask needs a border of `radius` pixels around the
            // original so the stroke is not clipped at the edges.
            let mut padded = vec![0u8; ((width + radius * 2) * (height + radius * 2)) as usize];
            let stride = (width + radius * 2) as usize;
            for y in 0..height as usize {
                let src = &coverage[y * width as usize..(y + 1) * width as usize];
                let dst = &mut padded[(y + radius as usize) * stride + radius as usize
                    ..(y + radius as usize) * stride + radius as usize + src.len()];
                dst.copy_from_slice(src);
            }
            padded
        },
    })
}

fn rasterise(font: &FontVec, ch: char, size_px: f32) -> Option<GlyphMask> {
    let scale = PxScale::from(size_px);
    let glyph = Glyph {
        id: font.glyph_id(ch),
        scale,
        position: ab_glyph::point(0.0, 0.0),
    };
    let outlined = font.outline_glyph(glyph)?;
    let bounds = outlined.px_bounds();
    let width = bounds.width().ceil() as u32;
    let height = bounds.height().ceil() as u32;
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return None;
    }
    let mut coverage = vec![0u8; (width * height) as usize];
    outlined.draw(|x, y, c| {
        if x < width && y < height {
            let value = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
            coverage[(y * width + x) as usize] = value;
        }
    });
    if coverage.iter().all(|c| *c == 0) {
        return None;
    }
    Some(GlyphMask {
        width,
        height,
        left: bounds.min.x.floor() as i32,
        top: bounds.min.y.floor() as i32,
        coverage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyra_scene::{Align, Builder, Theme};

    fn renderer() -> Option<Renderer> {
        let source = FontSource::system()?;
        Renderer::new(400, 200, &source).ok()
    }

    /// With the artwork backdrop switched off, the cover must not reach the
    /// canvas: the OBS source's transparent background depends on this.
    #[test]
    fn disabling_the_artwork_backdrop_keeps_the_canvas_transparent() {
        let Some(mut renderer) = renderer() else {
            eprintln!("no system font, skipping");
            return;
        };
        let mut rgba = Vec::new();
        for y in 0..8u32 {
            for x in 0..8u32 {
                rgba.extend_from_slice(&[(x * 31) as u8, (y * 31) as u8, 90, 255]);
            }
        }
        let png = png::encode(8, 8, &rgba);
        assert!(renderer.set_artwork(Some(&png)), "artwork loaded");

        let metrics = renderer.metrics();
        let lyrics = lyra_model::Lyrics::new();
        let theme = lyra_scene::Theme {
            artwork: false,
            backdrop: None,
            ..lyra_scene::Theme::default()
        };
        let scene = lyra_scene::Builder::new(&lyrics, &theme, &metrics, 96, 48)
            .build(0, &mut lyra_model::Cursor::new());
        assert!(
            !scene
                .cmds
                .iter()
                .any(|cmd| matches!(cmd, Cmd::Backdrop { .. })),
            "no backdrop command without the artwork theme"
        );
        let pixels = renderer.render(&scene).to_vec();
        assert_eq!(pixels[3], 0, "the corner stays transparent over a cover");

        let theme = lyra_scene::Theme {
            artwork: true,
            backdrop: None,
            ..lyra_scene::Theme::default()
        };
        let scene = lyra_scene::Builder::new(&lyrics, &theme, &metrics, 96, 48)
            .build(0, &mut lyra_model::Cursor::new());
        let pixels = renderer.render(&scene).to_vec();
        assert_eq!(pixels[3], 255, "the artwork backdrop is opaque");
    }
    /// The OBS source relies on this: no backdrop means a canvas whose empty
    /// pixels keep zero alpha, so OBS composites the text over the scene.
    /// Not an assertion, a measurement: the stroke adds sixteen glyph blits per
    /// character, so its cost belongs in the record rather than in a guess.
    #[test]
    fn outline_cost_is_measured() {
        let Some(mut renderer) = renderer() else {
            eprintln!("no system font, skipping");
            return;
        };
        let lyrics = fixture();
        let metrics = renderer.metrics();
        for outline in [
            None,
            Some(lyra_scene::Outline {
                px: 2.0,
                color: lyra_scene::Color::rgb(1.0, 1.0, 1.0),
            }),
        ] {
            let theme = lyra_scene::Theme {
                outline,
                backdrop: None,
                ..lyra_scene::Theme::default()
            };
            let mut cursor = lyra_model::Cursor::new();
            let scene = lyra_scene::Builder::new(&lyrics, &theme, &metrics, 1200, 300)
                .build(1500, &mut cursor);
            let started = std::time::Instant::now();
            for _ in 0..20 {
                renderer.render(&scene);
            }
            let each = started.elapsed() / 20;
            eprintln!(
                "outline {:?}: {:.2} ms per frame, {} glyph commands",
                theme.outline.is_some(),
                each.as_secs_f64() * 1000.0,
                scene
                    .cmds
                    .iter()
                    .filter(|c| matches!(c, lyra_scene::Cmd::Glyph { .. }))
                    .count()
            );
        }
    }

    fn fixture() -> lyra_model::Lyrics {
        let mut lyrics = lyra_model::Lyrics {
            lines: vec![
                lyra_model::Line::plain("the first line starts the clock", 1000, 4000),
                lyra_model::Line::plain("and the second one follows", 4000, 7000),
            ],
            ..lyra_model::Lyrics::new()
        };
        lyrics.normalize();
        lyrics
    }
    #[test]
    fn a_panel_rounds_its_corners_and_keeps_its_centre() {
        let mut canvas = Canvas::new(160, 120);
        let fill = Color::rgb(1.0, 0.0, 0.0);
        canvas.panel(
            Rect::new(20.0, 20.0, 120.0, 80.0),
            24.0,
            fill,
            Color::TRANSPARENT,
            0.0,
        );
        let pixels = canvas.to_rgba();
        let at = |x: usize, y: usize| pixels[(y * 160 + x) * 4 + 3];
        assert_eq!(at(80, 60), 255, "the centre is opaque");
        assert!(at(21, 21) < 40, "the corner stays clear");
        assert!(at(80, 21) > 200, "the top edge is painted");
        assert!(at(21, 60) > 200, "the left edge is painted");
    }

    #[test]
    fn a_panel_border_sits_around_the_fill() {
        let mut canvas = Canvas::new(160, 120);
        let fill = Color::rgb(0.0, 0.0, 1.0);
        let border = Color::rgb(1.0, 0.0, 0.0);
        canvas.panel(Rect::new(20.0, 20.0, 120.0, 80.0), 12.0, fill, border, 4.0);
        let pixels = canvas.to_rgba();
        let at = |x: usize, y: usize| {
            let i = (y * 160 + x) * 4;
            (pixels[i] as u32, pixels[i + 1] as u32, pixels[i + 2] as u32)
        };
        let (r, g, b) = at(80, 22);
        assert!(
            r > 200 && b < 40,
            "the border is red at the top edge: {r} {g} {b}"
        );
        let (r, g, b) = at(80, 60);
        assert!(
            b > 200 && r < 40,
            "the fill is blue in the middle: {r} {g} {b}"
        );
    }

    #[test]
    fn a_panel_without_a_radius_matches_a_rect() {
        let mut rounded = Canvas::new(160, 120);
        let mut squared = Canvas::new(160, 120);
        let color = Color::rgba(0.2, 0.4, 0.6, 0.8);
        let rect = Rect::new(30.0, 25.0, 60.0, 40.0);
        rounded.panel(rect, 0.0, color, Color::TRANSPARENT, 0.0);
        squared.fill_rect(rect, color);
        assert_eq!(rounded.to_rgba(), squared.to_rgba());
    }
    #[test]
    fn a_scene_without_a_backdrop_stays_transparent() {
        let Some(mut renderer) = renderer() else {
            eprintln!("no system font, skipping");
            return;
        };
        let metrics = renderer.metrics();
        let lyrics = lyra_model::Lyrics::new();

        let theme = lyra_scene::Theme {
            backdrop: None,
            ..lyra_scene::Theme::default()
        };
        let scene = lyra_scene::Builder::new(&lyrics, &theme, &metrics, 200, 100)
            .build(0, &mut lyra_model::Cursor::new());
        let pixels = renderer.render(&scene).to_vec();
        assert_eq!(pixels[3], 0, "the top-left corner is fully transparent");
        assert!(
            pixels.chunks_exact(4).all(|pixel| pixel[3] == 0),
            "nothing is drawn, so nothing is opaque"
        );

        let theme = lyra_scene::Theme {
            backdrop: Some(lyra_scene::Color::rgb(0.1, 0.2, 0.3)),
            ..lyra_scene::Theme::default()
        };
        let scene = lyra_scene::Builder::new(&lyrics, &theme, &metrics, 200, 100)
            .build(0, &mut lyra_model::Cursor::new());
        let pixels = renderer.render(&scene).to_vec();
        assert_eq!(pixels[3], 255, "a backdrop fills the frame");
    }

    #[test]
    fn canvas_blend_accumulates_alpha() {
        let mut canvas = Canvas::new(2, 2);
        canvas.fill_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Color::rgb(1.0, 0.0, 0.0));
        assert_eq!(canvas.pixels[3], 255);
        assert_eq!(canvas.pixels[2], 255);
        assert_eq!(canvas.covered_pixels(), 1);
    }

    #[test]
    fn rects_are_clipped_to_the_canvas() {
        let mut canvas = Canvas::new(4, 4);
        canvas.fill_rect(
            Rect::new(-10.0, -10.0, 100.0, 100.0),
            Color::rgb(1.0, 1.0, 1.0),
        );
        assert_eq!(canvas.covered_pixels(), 16);
    }

    #[test]
    fn renders_glyph_pixels() {
        let Some(mut renderer) = renderer() else {
            eprintln!("no system font, skipping");
            return;
        };
        let metrics = renderer.metrics();
        let mut lyrics = lyra_model::Lyrics {
            lines: vec![lyra_model::Line::plain("Hamburgefonstiv", 0, 10_000)],
            ..lyra_model::Lyrics::new()
        };
        lyrics.normalize();
        let theme = Theme {
            font_px: 40.0,
            align: Align::Left,
            margin_px: 10.0,
            shadow: None,
            lines_ahead: 0,
            ..Theme::default()
        };
        let builder = Builder::new(&lyrics, &theme, &metrics, 400, 100);
        let mut cursor = lyrics.cursor();
        let scene = builder.build(1_000, &mut cursor);
        renderer.render(&scene);
        assert!(
            renderer.canvas().covered_pixels() > 100,
            "expected visible text"
        );
    }

    #[test]
    fn cjk_renders_when_the_font_has_it() {
        let Some(mut renderer) = renderer() else {
            eprintln!("no system font, skipping");
            return;
        };
        let metrics = renderer.metrics();
        let mut lyrics = lyra_model::Lyrics {
            lines: vec![lyra_model::Line::plain("中文歌词", 0, 10_000)],
            ..lyra_model::Lyrics::new()
        };
        lyrics.normalize();
        let theme = Theme {
            font_px: 48.0,
            shadow: None,
            lines_ahead: 0,
            ..Theme::default()
        };
        let builder = Builder::new(&lyrics, &theme, &metrics, 400, 100);
        let mut cursor = lyrics.cursor();
        let scene = builder.build(1_000, &mut cursor);
        renderer.render(&scene);
        assert!(
            renderer.canvas().covered_pixels() > 200,
            "expected visible CJK text"
        );
    }

    #[test]
    fn empty_scene_is_transparent() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let scene = Scene {
            width: 10,
            height: 10,
            time_ms: 0,
            line_index: None,
            cmds: Vec::new(),
        };
        renderer.render(&scene);
        assert_eq!(renderer.canvas().covered_pixels(), 0);
    }

    #[test]
    fn masks_are_cached_per_size() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let a = renderer.mask('A', 20.0).is_some();
        let b = renderer.mask('A', 20.0).is_some();
        assert_eq!(a, b);
        assert_eq!(renderer.masks.len(), 1);
    }

    #[test]
    fn text_metrics_are_positive() {
        let Some(renderer) = renderer() else { return };
        let metrics = renderer.metrics();
        assert!(metrics.advance_px('a', 40.0) > 0.0);
        assert!(metrics.line_height_px(40.0) > 40.0);
    }

    #[test]
    fn missing_glyphs_do_not_panic() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let _ = renderer.mask('\u{10FFFD}', 20.0);
        let _ = renderer.mask('\0', 20.0);
    }
    #[test]
    fn backdrop_drifts_and_stays_opaque() {
        let source = match FontSource::system() {
            Some(source) => source,
            None => return,
        };
        let mut renderer = Renderer::new(96, 48, &source).expect("renderer");

        // A gradient cover, so a shifted window samples different pixels.
        let mut rgba = Vec::new();
        for y in 0..8u32 {
            for x in 0..8u32 {
                rgba.extend_from_slice(&[(x * 31) as u8, (y * 31) as u8, 90, 255]);
            }
        }
        let png = png::encode(8, 8, &rgba);
        assert!(renderer.set_artwork(Some(&png)));

        let scene_at = |time_ms: i64| Scene {
            width: 96,
            height: 48,
            time_ms,
            line_index: None,
            cmds: vec![Cmd::Backdrop {
                opacity: 1.0,
                blur: 4.0,
                scrim: 0.2,
            }],
        };

        let first = renderer.render(&scene_at(0)).to_vec();
        let later = renderer.render(&scene_at(45_000)).to_vec();

        assert_ne!(first, later, "the backdrop moves over time");
        assert!(
            first.chunks_exact(4).all(|p| p[3] == 255),
            "the drift never exposes an unpainted edge"
        );
        assert!(later.chunks_exact(4).all(|p| p[3] == 255));
    }

    fn wipe_scene(x: f32, feather: f32, base: Color, sung: Color) -> Scene {
        Scene {
            width: 200,
            height: 80,
            time_ms: 0,
            line_index: None,
            cmds: vec![Cmd::Glyph {
                rect: Rect::new(30.0, 10.0, 80.0, 60.0),
                ch: 'M',
                color: base,
                layer: Layer::Text,
                size_px: 60.0,
                wipe: Some(Wipe { x, feather, sung }),
                stroke_px: 0.0,
                gradient: None,
            }],
        }
    }

    fn red_of(frame: &[u8]) -> Vec<u8> {
        frame
            .chunks_exact(4)
            .filter(|p| p[3] > 0)
            .map(|p| p[2])
            .collect()
    }

    #[test]
    fn a_wipe_lights_the_elapsed_side_of_the_boundary() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let base = Color::rgb(0.0, 0.0, 0.0);
        let sung = Color::rgb(1.0, 0.0, 0.0);
        // The elapsed part of the line is the sung colour, so a boundary past the
        // glyph lights it and one before the glyph leaves it in the base colour.
        // Rendering the same glyph at both boundaries is what pins the direction.
        let behind = red_of(renderer.render(&wipe_scene(120.0, 0.0, base, sung)));
        let ahead = red_of(renderer.render(&wipe_scene(20.0, 0.0, base, sung)));
        let sum = |values: &[u8]| values.iter().map(|v| *v as u32).sum::<u32>();
        assert!(!behind.is_empty(), "the glyph is drawn");
        assert!(
            sum(&behind) > sum(&ahead) * 2,
            "a boundary past the glyph lights it"
        );
    }

    #[test]
    fn a_feathered_wipe_produces_intermediate_colours() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let base = Color::rgb(0.0, 0.0, 0.0);
        let sung = Color::rgb(1.0, 0.0, 0.0);
        let mut distinct = |x: f32, feather: f32| {
            let values = red_of(renderer.render(&wipe_scene(x, feather, base, sung)));
            let mut set: Vec<u8> = values;
            set.sort_unstable();
            set.dedup();
            set.len()
        };
        let hard = distinct(70.0, 0.0);
        let soft = distinct(70.0, 40.0);
        assert!(soft > hard + 4, "feather {soft} against hard {hard}");
    }
}
