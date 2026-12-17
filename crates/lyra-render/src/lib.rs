//! Software rasteriser for lyric scenes.
//!
//! Everything here is CPU-side: `lyra-scene` produces draw commands, this crate
//! turns them into premultiplied BGRA pixels, and `png` writes those pixels out
//! so a frame can be inspected without a window. The same buffer is what a
//! layered window uploads, so what the tests check is what ships.
//!
//! Text is placed per character with `ab_glyph`, from a system font and the
//! families that stand in for what it lacks. Glyph coverage is cached by character
//! and quantised size, which is enough for an overlay that draws tens of glyphs
//! per frame; a GPU backend would replace this with an atlas texture but keep the
//! same metrics.

#![deny(unsafe_code)]

pub mod artwork;
mod faces;
pub mod fonts;

#[cfg(windows)]
pub mod window;

pub mod png;
pub mod spectrum;
pub mod sprite;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use ab_glyph::{Font, FontVec, Glyph, PxScale, ScaleFont};
use faces::Faces;
use lyra_scene::{Cmd, Color, GlyphOrientation, Gradient, Rect, Scene, TextMetrics, Wipe};
use sprite::Sprite;

/// Where a font is: a file, the face inside a collection, and what to look for
/// when it lacks a character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontSource {
    pub path: String,
    pub index: u32,
    /// The style the stand-ins should have as well. A face that is not bold is
    /// drawn with thicker strokes when this asks for bold.
    pub bold: bool,
    pub italic: bool,
    /// A family to ask before the built-in stand-ins.
    pub fallback: Option<String>,
}

impl FontSource {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            index: 0,
            bold: false,
            italic: false,
            fallback: None,
        }
    }

    /// Ask this family first for a character the font lacks.
    ///
    /// The families Windows ships for each script follow after it, and they are
    /// also what is left when it is not installed.
    pub fn with_fallback(mut self, family: Option<&str>) -> Self {
        self.fallback = family.map(str::to_string);
        self
    }

    /// Read and parse the font, and tell whether the renderer must thicken its
    /// strokes: the caller asked for bold and the family has no bold face, as
    /// SimHei and KaiTi have none. Windows draws those bold the same way.
    fn load(&self) -> Result<faces::Loaded, String> {
        let data = std::fs::read(&self.path)
            .map_err(|e| format!("cannot read font {}: {e}", self.path))?;
        let embolden = self.bold && !fonts::is_bold_face(&data, self.index);
        let font = FontVec::try_from_vec_and_index(data, self.index)
            .map_err(|e| format!("cannot parse font {}: {e}", self.path))?;
        Ok(faces::Loaded { font, embolden })
    }

    /// Windows spells its own folder in more than one way.
    fn is_same_face(&self, other: &Self) -> bool {
        self.index == other.index && self.path.eq_ignore_ascii_case(&other.path)
    }

    /// Load a family by name, e.g. `Segoe UI` or `Microsoft YaHei`.
    pub fn named(family: &str) -> Option<Self> {
        Self::styled(family, false, false)
    }

    /// Load a family in a given style, falling back to the closest face the
    /// family ships.
    pub fn styled(family: &str, bold: bool, italic: bool) -> Option<Self> {
        fonts::resolve_face(family, bold, italic).map(|(path, index)| Self {
            index,
            bold,
            italic,
            ..Self::new(path.to_string_lossy())
        })
    }

    /// The system font in another weight, as far as it has one.
    pub fn system_styled(bold: bool, italic: bool) -> Option<Self> {
        // The families of [`FontSource::system`], which looks for their regular
        // faces by file name.
        const FAMILIES: [&str; 5] = ["Microsoft YaHei", "SimHei", "DengXian", "Segoe UI", "Arial"];
        let styled = || {
            FAMILIES
                .iter()
                .find_map(|family| Self::styled(family, bold, italic))
        };
        let source = if bold || italic { styled() } else { None };
        source.or_else(Self::system)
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
                    index: *index,
                    ..Self::new(*path)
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
        self.blit_mask_at(mask, origin_x, origin_y, color, Some(gradient), wipe, false);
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
        self.blit_mask_at(mask, origin_x, origin_y, color, None, wipe, false);
    }

    /// Draw a mask at an absolute origin, with the wipe and gradient travelling
    /// along x for horizontal glyphs or along y for vertical ones.
    fn blit_mask_at(
        &mut self,
        mask: &GlyphMask,
        origin_x: i32,
        origin_y: i32,
        color: Color,
        gradient: Option<Gradient>,
        wipe: Option<&Wipe>,
        vertical: bool,
    ) {
        let (start, length) = if vertical {
            (origin_y, mask.height as i32)
        } else {
            (origin_x, mask.width as i32)
        };
        // A halo that the voice has not reached: nobody sees it.
        let ahead = |wipe: &Wipe| start as f32 > wipe.x + wipe.feather * 0.5;
        if color.a <= 0.0 && wipe.map_or(true, ahead) {
            return;
        }
        let base = color;
        for gy in 0..mask.height {
            for gx in 0..mask.width {
                let coverage = mask.sample(gx, gy) as f32 / 255.0;
                if coverage <= 0.0 {
                    continue;
                }
                let pos = if vertical {
                    (origin_y + gy as i32) as f32 + 0.5
                } else {
                    (origin_x + gx as i32) as f32 + 0.5
                };
                let begin = start as f32;
                let end = (start + length) as f32;
                // The elapsed part of the line is the sung colour, so everything
                // before the boundary (left of it in a row, above it in a column)
                // is sung and everything after it is not.
                let sung = |wipe: &Wipe| gradient.map_or(wipe.sung, |g| g.at(pos));
                let pixel = match wipe {
                    None => base,
                    Some(wipe) if begin > wipe.x + wipe.feather * 0.5 => base,
                    Some(wipe) if end < wipe.x - wipe.feather * 0.5 => sung(wipe),
                    Some(wipe) => {
                        let from = sung(wipe);
                        let edge = wipe.feather.max(0.0);
                        let t = if edge <= 0.0 {
                            if pos >= wipe.x {
                                1.0
                            } else {
                                0.0
                            }
                        } else {
                            ((pos - (wipe.x - edge * 0.5)) / edge).clamp(0.0, 1.0)
                        };
                        // Smoothstep keeps the leading and trailing edges soft.
                        let t = t * t * (3.0 - 2.0 * t);
                        Color::lerp(from, base, t)
                    }
                };
                self.blend(origin_x + gx as i32, origin_y + gy as i32, pixel, coverage);
            }
        }
    }

    /// Copy the surface into an RGBA buffer with straight colours, which is what a
    /// PNG stores: here they are multiplied by the alpha, there they are not.
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len());
        for px in self.pixels.chunks_exact(4) {
            let alpha = u32::from(px[3]);
            let straight = |value: u8| {
                let whole = (u32::from(value) * 255 + alpha / 2).checked_div(alpha);
                whole.unwrap_or(0).min(255) as u8
            };
            out.extend_from_slice(&[straight(px[2]), straight(px[1]), straight(px[0]), px[3]]);
        }
        out
    }

    /// Write the surface into a BGRA buffer with straight colours, which is what
    /// libobs blends. It does so for every frame, so most pixels take a short way.
    pub fn write_straight_bgra(&self, out: &mut Vec<u8>) {
        out.resize(self.pixels.len(), 0);
        for (dst, src) in out.chunks_exact_mut(4).zip(self.pixels.chunks_exact(4)) {
            match src[3] {
                0 => dst.fill(0),
                255 => dst.copy_from_slice(src),
                alpha => {
                    // One division for the three. It is not exact, so a bit more than
                    // a half is added, or it would decide which way a half goes.
                    let scale = 255.0 / f32::from(alpha);
                    for (dst, src) in dst.iter_mut().zip(&src[..3]) {
                        *dst = (f32::from(*src) * scale + 0.5001).min(255.0) as u8;
                    }
                    dst[3] = alpha;
                }
            }
        }
    }

    /// Number of pixels with any coverage, used by tests.
    pub fn covered_pixels(&self) -> usize {
        self.pixels.chunks_exact(4).filter(|p| p[3] > 0).count()
    }
}

/// Font metrics that match what the rasteriser will draw.
pub struct FontMetrics {
    faces: Arc<Faces>,
}

impl TextMetrics for FontMetrics {
    fn advance_px(&self, ch: char, size_px: f32) -> f32 {
        let Some(face) = self.faces.face_for(ch) else {
            return 0.0;
        };
        let scaled = face.font.as_scaled(PxScale::from(size_px * face.scale));
        let advance = scaled.h_advance(face.id);
        // A combining mark has no width of its own. The box for a character no
        // font has needs some, whatever the font says.
        let known = face.id.0 != 0;
        if advance.is_finite() && (advance > 0.0 || known) {
            // Thickened strokes reach out on both sides. The pen moves on by one
            // side's worth, so neighbours come no closer than half of it.
            let bolder = if face.embolden && advance > 0.0 {
                embolden_reach(size_px)
            } else {
                0.0
            };
            advance.max(0.0) + bolder
        } else {
            size_px * 0.5
        }
    }

    fn line_height_px(&self, size_px: f32) -> f32 {
        let scaled = self.faces.main().as_scaled(PxScale::from(size_px));
        let height = scaled.ascent() - scaled.descent() + scaled.line_gap();
        height.max(size_px * 1.1)
    }
}

/// Once the glyph masks weigh more than this, they are made anew as they are needed.
///
/// A song has a few hundred characters, but an overlay runs for days and a font of
/// thousands of characters in large sizes adds up.
const MASK_CACHE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MaskKey {
    ch: char,
    /// Size in quarter pixels, so float jitter does not thrash the cache.
    quarter_px: u32,
    /// Stroke width in quarter pixels; zero means the plain mask.
    stroke_quarter_px: u32,
    /// Turned a quarter clockwise, for vertical punctuation.
    rotated: bool,
}

/// Rasterises scenes into a reusable canvas.
pub struct Renderer {
    faces: Arc<Faces>,
    masks: HashMap<MaskKey, Option<GlyphMask>>,
    /// What the masks weigh together.
    mask_bytes: usize,
    sprites: HashMap<usize, Sprite>,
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
        Ok(Self {
            faces: Arc::new(Faces::load(source)?),
            masks: HashMap::new(),
            mask_bytes: 0,
            sprites: HashMap::new(),
            canvas: Canvas::new(width, height),
            artwork: None,
            backdrop: None,
            backdrop_key: None,
            artwork_generation: 0,
            backdrop_margin: 0,
            backdrop_width: 0,
        })
    }

    /// Draw with another font from now on. The artwork and the sprites stay, and
    /// so does the old font when the new one cannot be read.
    pub fn set_font(&mut self, source: &FontSource) -> Result<(), String> {
        self.faces = Arc::new(Faces::load(source)?);
        self.forget_masks();
        Ok(())
    }

    fn forget_masks(&mut self) {
        self.masks.clear();
        self.mask_bytes = 0;
    }

    pub fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    pub fn metrics(&self) -> FontMetrics {
        FontMetrics {
            faces: Arc::clone(&self.faces),
        }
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
        let key = mask_key(ch, size_px, 0.0, false);
        self.masks
            .entry(key)
            .or_insert_with(|| rasterise(&self.faces, ch, size_px))
            .as_ref()
    }

    /// Load a sprite into `slot`, decoding PNG or JPEG bytes.
    ///
    /// A style package resolves its `decorations` to slot indexes; the renderer
    /// only knows pixels. Returns false when the bytes do not decode, so a bad
    /// image costs a warning rather than a frame.
    pub fn set_sprite(&mut self, slot: usize, bytes: &[u8]) -> bool {
        let Some(sprite) = Sprite::decode(bytes) else {
            return false;
        };
        self.sprites.insert(slot, sprite);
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
        // Never in the middle of a frame, so the frame that goes over still has all
        // of its own. The next one needs tens of glyphs again, not thousands.
        if self.mask_bytes > MASK_CACHE_BYTES {
            self.forget_masks();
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
            faces,
            masks,
            mask_bytes,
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
                    at,
                    image,
                    opacity,
                    pose,
                } => {
                    if let Some(sprite) = sprites.get(image) {
                        if let Some(pose) = pose {
                            canvas.blit_transformed(sprite, *rect, *at, *opacity, *pose);
                        } else {
                            canvas.blit_sprite(sprite, *rect, *at, *opacity);
                        }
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
                    size_px,
                    wipe,
                    stroke_px,
                    gradient,
                    orientation,
                    ..
                } => {
                    let stroke = stroke_px.max(0.0);
                    let rotated = *orientation == GlyphOrientation::VerticalRotated;
                    let vertical = !matches!(orientation, GlyphOrientation::Horizontal);
                    let key = mask_key(*ch, *size_px, stroke, rotated);
                    let mask = masks.entry(key).or_insert_with(|| {
                        let base = rasterise(faces, *ch, *size_px);
                        let mask = if stroke > 0.0 {
                            base.map(|mask| dilate(&mask, stroke))
                        } else {
                            base
                        };
                        let mask = if rotated {
                            mask.map(|mask| rotate_clockwise(&mask))
                        } else {
                            mask
                        };
                        *mask_bytes += mask.as_ref().map_or(0, |mask| mask.coverage.len());
                        mask
                    });
                    if let Some(mask) = mask.as_ref() {
                        let (origin_x, origin_y) = if rotated {
                            // Turned glyphs are centred on the cell's middle rather
                            // than on a horizontal pen and baseline.
                            let cx = rect.x + rect.w * 0.5;
                            let cy = rect.y + rect.h * 0.5;
                            (
                                (cx - mask.width as f32 * 0.5).round() as i32,
                                (cy - mask.height as f32 * 0.5).round() as i32,
                            )
                        } else {
                            let scaled = faces.main().as_scaled(PxScale::from(*size_px));
                            let baseline = rect.y + scaled.ascent();
                            (
                                rect.x.round() as i32 + mask.left,
                                baseline.round() as i32 + mask.top,
                            )
                        };
                        canvas.blit_mask_at(
                            mask,
                            origin_x,
                            origin_y,
                            *color,
                            *gradient,
                            wipe.as_ref(),
                            vertical,
                        );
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
fn mask_key(ch: char, size_px: f32, stroke_px: f32, rotated: bool) -> MaskKey {
    MaskKey {
        ch,
        quarter_px: (size_px * 4.0).round().max(4.0) as u32,
        stroke_quarter_px: (stroke_px * 4.0).round().max(0.0) as u32,
        rotated,
    }
}

/// A stroke wider than this is a blob, and growing a mask by it takes too long.
const MAX_STROKE_PX: f32 = 64.0;

/// Turn a coverage mask a quarter clockwise about its own bounding box.
///
/// Vertical punctuation is the same glyph as the horizontal one turned around
/// the centre of its character cell: brackets, long vowel marks and ellipses all
/// follow the column instead of crossing it.
fn rotate_clockwise(mask: &GlyphMask) -> GlyphMask {
    let (width, height) = (mask.width, mask.height);
    let mut coverage = vec![0u8; mask.coverage.len()];
    let new_width = height;
    for y in 0..height {
        for x in 0..width {
            let from = (y * width + x) as usize;
            let nx = height - 1 - y;
            let ny = x;
            coverage[(ny * new_width + nx) as usize] = mask.coverage[from];
        }
    }
    GlyphMask {
        width: height,
        height: width,
        left: 0,
        top: 0,
        coverage,
    }
}

/// Grow a glyph mask by `radius` pixels, so one blit draws a stroke.
///
/// A separable max filter, horizontal then vertical, paid once per cached glyph
/// rather than once per frame. The result is larger than the glyph's own box by
/// `radius` on every side, because that is where the stroke is: pixel `n` of the
/// grown mask sits over pixel `n - radius` of the glyph and sees `radius` pixels
/// to both sides, which is `n - 2 * radius ..= n`.
fn dilate(mask: &GlyphMask, radius: f32) -> GlyphMask {
    let radius = radius.round().clamp(1.0, MAX_STROKE_PX) as usize;
    let (width, height) = (mask.width as usize, mask.height as usize);
    let (grown_width, grown_height) = (width + radius * 2, height + radius * 2);
    let window = |n: usize, len: usize| n.saturating_sub(radius * 2)..(n + 1).min(len);

    let mut horizontal = vec![0u8; grown_width * height];
    for (row, out) in mask
        .coverage
        .chunks_exact(width)
        .zip(horizontal.chunks_exact_mut(grown_width))
    {
        for (x, best) in out.iter_mut().enumerate() {
            *best = row[window(x, width)].iter().copied().max().unwrap_or(0);
        }
    }
    let mut coverage = vec![0u8; grown_width * grown_height];
    for (y, out) in coverage.chunks_exact_mut(grown_width).enumerate() {
        for from in window(y, height) {
            let row = &horizontal[from * grown_width..(from + 1) * grown_width];
            for (best, value) in out.iter_mut().zip(row) {
                *best = (*best).max(*value);
            }
        }
    }
    GlyphMask {
        width: grown_width as u32,
        height: grown_height as u32,
        left: mask.left - radius as i32,
        top: mask.top - radius as i32,
        coverage,
    }
}

/// How far a bold made from a regular face reaches beyond its strokes: a pixel
/// at 48 px, about what a family's own bold face adds.
fn embolden_reach(size_px: f32) -> f32 {
    (size_px / 48.0).clamp(0.0, MAX_STROKE_PX)
}

/// Thicken a glyph by `reach` pixels on every side, for a bold the family does
/// not have.
///
/// A whole pixel is one more step of [`dilate`]. The fraction is a ring of that
/// strength, so the weight grows with the size instead of a pixel at a time.
fn embolden(mask: &GlyphMask, reach: f32) -> GlyphMask {
    let rings = reach.ceil().clamp(1.0, MAX_STROKE_PX);
    let mut grown = dilate(mask, rings);
    let share = (reach - (rings - 1.0)).clamp(0.0, 1.0);
    if share >= 1.0 {
        return grown;
    }
    // One ring less, in the frame of the grown mask: a ring further in.
    let inner = if rings > 1.0 {
        dilate(mask, rings - 1.0)
    } else {
        mask.clone()
    };
    let (dx, dy) = (
        (inner.left - grown.left) as usize,
        (inner.top - grown.top) as usize,
    );
    let width = grown.width as usize;
    for (y, row) in grown.coverage.chunks_exact_mut(width).enumerate() {
        for (x, value) in row.iter_mut().enumerate() {
            let within = x >= dx
                && y >= dy
                && x - dx < inner.width as usize
                && y - dy < inner.height as usize;
            let kept = if within {
                f32::from(inner.coverage[(y - dy) * inner.width as usize + (x - dx)])
            } else {
                0.0
            };
            let full = f32::from(*value);
            *value = (kept + (full - kept) * share).round() as u8;
        }
    }
    grown
}

fn rasterise(faces: &Faces, ch: char, size_px: f32) -> Option<GlyphMask> {
    if ch.is_whitespace() {
        return None;
    }
    let face = faces.face_for(ch)?;
    let glyph = Glyph {
        id: face.id,
        scale: PxScale::from(size_px * face.scale),
        position: ab_glyph::point(0.0, 0.0),
    };
    let outlined = face.font.outline_glyph(glyph)?;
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
    let mask = GlyphMask {
        width,
        height,
        left: bounds.min.x.floor() as i32,
        top: bounds.min.y.floor() as i32,
        coverage,
    };
    // A family without a bold face is made bold here.
    Some(if face.embolden {
        embolden(&mask, embolden_reach(size_px))
    } else {
        mask
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyra_scene::{Align, Builder, Layer, Theme};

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

    #[cfg(windows)]
    #[test]
    fn the_system_font_has_a_bold_face() {
        let Some(regular) = FontSource::system() else {
            eprintln!("no system font, skipping");
            return;
        };
        assert_eq!(
            FontSource::system_styled(false, false),
            Some(regular.clone())
        );
        let bold = FontSource::system_styled(true, false).expect("it has a regular face");
        assert!(bold.bold && !bold.italic);
        if FontSource::named("Microsoft YaHei").is_some() {
            assert_ne!(bold.path.to_lowercase(), regular.path.to_lowercase());
        }
    }

    #[cfg(windows)]
    #[test]
    fn another_font_redraws_the_text_and_keeps_the_pictures() {
        let (Some(first), Some(second)) =
            (FontSource::named("Arial"), FontSource::named("Georgia"))
        else {
            eprintln!("Arial or Georgia is not installed, skipping");
            return;
        };
        let mut renderer = Renderer::new(400, 200, &first).unwrap();
        let png = png::encode(8, 8, &[200, 40, 40, 255].repeat(64));
        assert!(renderer.set_artwork(Some(&png)));
        assert!(renderer.set_sprite(0, &png));

        let mut lyrics = lyra_model::Lyrics::new();
        lyrics.lines.push(lyra_model::Line::plain("Rg", 0, 10_000));
        let theme = Theme {
            decorations: vec![lyra_scene::Decoration::default()],
            ..Theme::default()
        };
        let frame = |renderer: &mut Renderer| {
            let metrics = renderer.metrics();
            let scene = Builder::new(&lyrics, &theme, &metrics, 400, 200)
                .build(5_000, &mut lyra_model::Cursor::new());
            renderer.render(&scene).to_vec()
        };
        let with_first = frame(&mut renderer);
        renderer.set_font(&second).unwrap();
        let with_second = frame(&mut renderer);
        assert!(with_first != with_second, "the text changes its face");
        assert!(renderer.has_artwork());
        // The sprite in the corner and the artwork under it.
        assert_eq!(with_first[..64 * 4], with_second[..64 * 4]);

        let missing = FontSource::new("C:/no/such/font.ttf");
        assert!(renderer.set_font(&missing).is_err());
        assert!(frame(&mut renderer) == with_second, "the old font stays");
        // Going back gives the first picture again.
        renderer.set_font(&first).unwrap();
        assert!(frame(&mut renderer) == with_first);
    }

    #[test]
    fn growing_a_mask_reaches_past_its_own_box() {
        // One dot in the corner of a 3x2 mask, grown by two pixels.
        let mask = GlyphMask {
            width: 3,
            height: 2,
            left: 10,
            top: -20,
            coverage: vec![200, 0, 0, 0, 0, 0],
        };
        let grown = dilate(&mask, 2.0);
        assert_eq!((grown.width, grown.height), (7, 6));
        assert_eq!((grown.left, grown.top), (8, -22));
        for y in 0..grown.height {
            for x in 0..grown.width {
                // The dot is at (2, 2) of the grown mask.
                let covered = x.abs_diff(2) <= 2 && y.abs_diff(2) <= 2;
                let expected = if covered { 200 } else { 0 };
                assert_eq!(grown.sample(x, y), expected, "({x}, {y})");
            }
        }
        // A silly stroke is bounded rather than allocated.
        assert_eq!(dilate(&mask, 1.0e9).width, 3 + 2 * MAX_STROKE_PX as u32);
    }

    #[test]
    fn an_outline_grows_the_drawn_text_on_every_side() {
        let Some(mut renderer) = renderer() else {
            eprintln!("no system font, skipping");
            return;
        };
        let metrics = renderer.metrics();
        let mut lyrics = lyra_model::Lyrics::new();
        lyrics.lines.push(lyra_model::Line::plain("H", 0, 10_000));
        let mut drawn = |outline: Option<lyra_scene::Outline>| {
            let theme = Theme {
                outline,
                shadow: None,
                glow: 0.0,
                backdrop: None,
                artwork: false,
                ..Theme::default()
            };
            let scene = Builder::new(&lyrics, &theme, &metrics, 400, 200)
                .build(5_000, &mut lyra_model::Cursor::new());
            renderer.render(&scene);
            let canvas = renderer.canvas();
            let inked = |x: u32, y: u32| canvas.pixels[((y * 400 + x) * 4 + 3) as usize] > 0;
            let columns: Vec<u32> = (0..400)
                .filter(|x| (0..200).any(|y| inked(*x, y)))
                .collect();
            let rows: Vec<u32> = (0..200)
                .filter(|y| (0..400).any(|x| inked(x, *y)))
                .collect();
            [
                *columns.first().expect("text was drawn"),
                *rows.first().expect("text was drawn"),
                400 - columns[columns.len() - 1],
                200 - rows[rows.len() - 1],
            ]
        };
        let plain = drawn(None);
        for px in [2u32, 6] {
            let outlined = drawn(Some(lyra_scene::Outline {
                px: px as f32,
                color: lyra_scene::Color::rgb(1.0, 1.0, 1.0),
            }));
            // Left, top, right and bottom margins all shrink by the stroke.
            assert_eq!(outlined, plain.map(|margin| margin - px), "{px} px");
        }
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
    fn the_glyph_cache_starts_over_when_it_has_grown_too_large() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let text = |renderer: &Renderer, text: &str| {
            let mut lyrics = lyra_model::Lyrics::new();
            lyrics.lines = vec![lyra_model::Line::plain(text, 0, 10_000)];
            lyrics.normalize();
            let theme = Theme {
                outline: Some(lyra_scene::Outline::default()),
                ..Theme::default()
            };
            Builder::new(&lyrics, &theme, &renderer.metrics(), 400, 100)
                .build(1_000, &mut lyrics.cursor())
        };
        let weight = |renderer: &Renderer| -> usize {
            let masks = renderer.masks.values().flatten();
            masks.map(|mask| mask.coverage.len()).sum()
        };

        let scene = text(&renderer, "abc");
        renderer.render(&scene);
        let (count, bytes) = (renderer.masks.len(), renderer.mask_bytes);
        assert!(count >= 6, "each letter and its stroke: {count}");
        assert_eq!(bytes, weight(&renderer));
        // The same text again: nothing new, and nothing is thrown away.
        renderer.render(&scene);
        assert_eq!((renderer.masks.len(), renderer.mask_bytes), (count, bytes));

        let other = text(&renderer, "xyz");
        renderer.mask_bytes = MASK_CACHE_BYTES + 1;
        renderer.render(&other);
        assert_eq!(renderer.masks.len(), count, "the letters before are gone");
        assert_eq!(renderer.mask_bytes, weight(&renderer));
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
                orientation: GlyphOrientation::Horizontal,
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
    fn a_halo_shows_around_what_has_been_sung_only() {
        let Some(source) = FontSource::system() else {
            eprintln!("no system font, skipping");
            return;
        };
        let mut renderer = Renderer::new(400, 80, &source).unwrap();
        // In the middle of the line: the pixels of either half that are not empty.
        let mut covered = |glow: f32| {
            let lyrics = lyra_model::Lyrics {
                lines: vec![lyra_model::Line::plain("mmmmmmmm", 0, 1_000)],
                ..lyra_model::Lyrics::new()
            };
            let theme = Theme {
                glow,
                shadow: None,
                backdrop: None,
                artwork: false,
                anchor: 0.2,
                ..Theme::sized(40.0)
            };
            let metrics = renderer.metrics();
            let scene = Builder::new(&lyrics, &theme, &metrics, 400, 80)
                .build(500, &mut lyra_model::Cursor::new());
            let pixels = renderer.render(&scene);
            let mut halves = [0, 0];
            for (index, px) in pixels.chunks_exact(4).enumerate() {
                halves[usize::from(index % 400 >= 200)] += usize::from(px[3] > 0);
            }
            halves
        };
        let (without, with) = (covered(0.0), covered(1.0));
        assert!(with[0] > without[0] * 5 / 4, "{without:?} then {with:?}");
        // The band of the wipe reaches over the middle.
        assert!(with[1] < without[1] * 9 / 8, "{without:?} then {with:?}");

        // It begins where the band does, not only where its middle is.
        let halo = |renderer: &mut Renderer, x: f32| {
            let scene = wipe_scene(x, 40.0, Color::TRANSPARENT, Color::WHITE);
            red_of(renderer.render(&scene)).len()
        };
        assert!(halo(&mut renderer, 25.0) > 0);
        assert_eq!(halo(&mut renderer, 5.0), 0);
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

    /// The scene that shows picture 0 at this place, and nothing else.
    fn picture_scene(width: u32, height: u32, rect: Rect, opacity: f32) -> Scene {
        Scene {
            width,
            height,
            time_ms: 0,
            line_index: None,
            cmds: vec![Cmd::Sprite {
                pose: None,
                rect,
                at: (0.0, 0.0),
                image: 0,
                opacity,
            }],
        }
    }

    /// The canvas after drawing this picture, as premultiplied BGRA pixels.
    fn drawn(
        picture: (u32, u32, &[[u8; 4]]),
        canvas: (u32, u32),
        rect: Rect,
        opacity: f32,
    ) -> Option<Vec<[u8; 4]>> {
        let mut renderer = renderer()?;
        let (width, height, rgba) = picture;
        assert!(renderer.set_sprite(0, &png::encode(width, height, &rgba.concat())));
        renderer.render(&picture_scene(canvas.0, canvas.1, rect, opacity));
        let pixels = renderer.canvas().pixels.chunks_exact(4);
        Some(pixels.map(|px| [px[0], px[1], px[2], px[3]]).collect())
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    #[test]
    fn a_picture_at_its_own_size_is_copied() {
        let half_red = [200, 100, 0, 128];
        let picture = [RED, GREEN, BLUE, WHITE, CLEAR, half_red];
        // Both ways to ask for it: no size, and the one it has.
        for size in [0.0, 1.0] {
            let rect = Rect::new(1.0, 1.0, 3.0 * size, 2.0 * size);
            let Some(pixels) = drawn((3, 2, &picture), (5, 4), rect, 1.0) else {
                return;
            };
            let row = |y: usize| &pixels[y * 5 + 1..y * 5 + 4];
            assert_eq!(
                row(1),
                [[0, 0, 255, 255], [0, 255, 0, 255], [255, 0, 0, 255]]
            );
            assert_eq!(row(2), [[255; 4], [0; 4], [0, 50, 100, 128]]);
            assert_eq!(pixels.iter().filter(|px| **px != [0; 4]).count(), 5);
        }
    }

    #[test]
    fn what_is_invisible_in_a_picture_does_not_colour_its_edge() {
        // Drawing programs leave black behind where nothing is.
        let Some(pixels) = drawn(
            (2, 1, &[WHITE, CLEAR]),
            (8, 2),
            Rect::new(0.0, 0.0, 8.0, 2.0),
            1.0,
        ) else {
            return;
        };
        assert_eq!(pixels[0], [255; 4]);
        assert_eq!(pixels[7], [0; 4]);
        for [b, g, r, a] in &pixels {
            assert!(b == a && g == a && r == a, "white only: {pixels:?}");
        }
        assert!(pixels[3][3] > 100 && pixels[4][3] < 155, "{pixels:?}");
    }

    #[test]
    fn a_picture_that_is_drawn_small_is_averaged() {
        // Stripes one pixel wide: skipping pixels would show some of them only.
        let stripe = |number: usize| [WHITE, [0, 0, 0, 255]][number % 2];
        let upright: Vec<[u8; 4]> = (0..64 * 64).map(|at| stripe(at % 64)).collect();
        let lying: Vec<[u8; 4]> = (0..64 * 64).map(|at| stripe(at / 64)).collect();
        for (picture, rect) in [31.0, 16.0, 9.0, 5.0]
            .map(|side| Rect::new(0.0, 0.0, side, side))
            .into_iter()
            .flat_map(|rect| [((64, 64, &upright[..]), rect), ((64, 64, &lying[..]), rect)])
            // Nothing but a line, whose other side cannot be halved. At an eighth of
            // the size each pixel would lie between two stripes by itself.
            .chain([
                ((64, 1, &upright[..64]), Rect::new(0.0, 0.0, 9.0, 1.0)),
                ((1, 64, &upright[..64]), Rect::new(0.0, 0.0, 1.0, 9.0)),
            ])
        {
            let Some(pixels) = drawn(picture, (40, 40), rect, 1.0) else {
                return;
            };
            let filled = pixels.iter().filter(|px| px[3] > 0);
            assert_eq!(filled.clone().count(), (rect.w * rect.h) as usize);
            for [b, _, _, a] in filled {
                assert_eq!(*a, 255);
                assert!(b.abs_diff(127) <= 34, "{b} at {rect:?}");
            }
        }
        // Drawn flat, it keeps what it has along the side that is not made smaller.
        let flat = Rect::new(0.0, 0.0, 64.0, 8.0);
        let pixels = drawn((64, 64, &upright), (64, 8), flat, 1.0).expect("a font");
        assert!((0..).zip(&pixels).all(|(at, px)| *px == stripe(at % 64)));
    }

    #[test]
    fn a_picture_lets_through_what_is_under_it() {
        let half_red = [255, 0, 0, 128];
        let picture = png::encode(4, 1, &[RED, half_red, CLEAR, half_red].concat());
        let sprite = Sprite::decode(&picture).expect("a picture");
        let mut canvas = Canvas::new(4, 1);
        canvas.fill_rect(Rect::new(0.0, 0.0, 3.0, 1.0), Color::rgb(0.0, 0.0, 1.0));
        let own_size = Rect::new(0.0, 0.0, 0.0, 0.0);
        // Blue, green, red, alpha. Nobody sees a picture of no opacity at all.
        for opacity in [f32::NAN, 0.0] {
            canvas.blit_sprite(&sprite, own_size, (0.0, 0.0), opacity);
            assert_eq!(canvas.pixels[..4], [255, 0, 0, 255]);
            assert_eq!(canvas.pixels[12..], [0; 4]);
        }
        canvas.blit_sprite(&sprite, own_size, (0.0, 0.0), 1.0);
        assert_eq!(canvas.pixels[..4], [0, 0, 255, 255]);
        assert_eq!(canvas.pixels[4..8], [127, 0, 128, 255]);
        assert_eq!(canvas.pixels[8..12], [255, 0, 0, 255]);
        assert_eq!(canvas.pixels[12..], [0, 0, 128, 128]);
    }

    #[test]
    fn a_picture_may_reach_over_the_edge_and_be_of_any_size() {
        let over = |x: f32, y: f32, w: f32, h: f32, opacity: f32| {
            drawn((1, 1, &[WHITE]), (4, 3), Rect::new(x, y, w, h), opacity)
                .map(|pixels| pixels.iter().map(|px| px[3]).collect::<Vec<_>>())
        };
        let Some(corner) = over(-1.0, -1.0, 3.0, 2.0, 1.0) else {
            return;
        };
        assert_eq!(corner, [255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let everything = Some(vec![255; 12]);
        assert_eq!(over(-9e9, -9e9, 1e12, 1e12, 1.0), everything);
        assert_eq!(over(0.0, 0.0, 4.0, 3.0, 7.0), everything);
        assert_eq!(over(0.0, 0.0, 4.0, 3.0, 0.5), Some(vec![128; 12]));
        for nothing in [
            over(0.0, 0.0, 4.0, 0.4, 1.0),
            over(4.0, 0.0, 4.0, 3.0, 1.0),
            over(-9e30, 0.0, 4.0, 3.0, 1.0),
            over(9e30, 9e30, 4.0, 3.0, 1.0),
            over(0.0, 0.0, 4.0, 3.0, 0.0),
            over(0.0, 0.0, 4.0, 3.0, f32::NAN),
        ] {
            assert_eq!(nothing, Some(vec![0; 12]));
        }
    }

    #[test]
    fn a_picture_hangs_from_its_anchor_with_a_size_and_without() {
        use lyra_scene::{Builder, Decoration, Theme};
        let Some(mut renderer) = renderer() else {
            return;
        };
        assert!(renderer.set_sprite(0, &png::encode(3, 2, &[RED; 6].concat())));
        let corners = [(0.0, 0), (0.5, 3), (1.0, 6)];
        for ((x, left), (y, top)) in corners.iter().flat_map(|a| corners.map(|b| (*a, b))) {
            for size_px in [(3.0, 2.0), (0.0, 0.0), (3.0, 0.0), (0.0, 2.0)] {
                let theme = Theme {
                    artwork: false,
                    backdrop: None,
                    decorations: vec![Decoration {
                        at: (x, y),
                        size_px,
                        ..Decoration::default()
                    }],
                    ..Theme::default()
                };
                let nothing = lyra_model::Lyrics::new();
                let scene = Builder::new(&nothing, &theme, &renderer.metrics(), 9, 8)
                    .build(0, &mut nothing.cursor());
                renderer.render(&scene);
                let pixels = renderer.canvas().pixels.chunks_exact(4);
                let filled: Vec<usize> = (0..)
                    .zip(pixels)
                    .filter(|(_, px)| px[3] > 0)
                    .map(|(at, _)| at)
                    .collect();
                let wanted: Vec<usize> = (top..top + 2)
                    .flat_map(|row| (left..left + 3).map(move |column| row * 9 + column))
                    .collect();
                assert_eq!(filled, wanted, "{size_px:?} at {x} {y}");
            }
        }
    }

    #[test]
    fn a_png_has_straight_colours() {
        let mut canvas = Canvas::new(3, 1);
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 1.0, 1.0),
            Color::rgba(1.0, 0.5, 0.0, 0.5),
        );
        canvas.fill_rect(Rect::new(1.0, 0.0, 1.0, 1.0), Color::rgb(1.0, 0.5, 0.0));
        let rgba = canvas.to_rgba();
        let close = |saw: &[u8], wanted: [u8; 4]| {
            let off = saw.iter().zip(wanted).map(|(a, b)| a.abs_diff(b));
            assert!(off.max() <= Some(2), "{saw:?} instead of {wanted:?}");
        };
        close(&rgba[..4], [255, 127, 0, 127]);
        close(&rgba[4..8], [255, 127, 0, 255]);
        assert_eq!(rgba[8..], [0; 4]);
    }

    /// Both ways to straight colours say the same, for every value there can be.
    #[test]
    fn obs_gets_the_colours_of_a_png() {
        let mut canvas = Canvas::new(256, 256);
        for (index, pixel) in canvas.pixels.chunks_exact_mut(4).enumerate() {
            let (value, alpha) = ((index % 256) as u8, (index / 256) as u8);
            pixel.copy_from_slice(&[value.min(alpha), value.min(alpha) / 2, 0, alpha]);
        }
        // What was in the buffer before, and how much, is of no account.
        for mut bgra in [Vec::new(), vec![99; 17], vec![99; 999_999]] {
            canvas.write_straight_bgra(&mut bgra);
            for pixel in bgra.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            assert!(bgra == canvas.to_rgba());
        }
    }

    fn vertical_scene(
        ch: char,
        orientation: GlyphOrientation,
        wipe: Option<Wipe>,
        gradient: Option<Gradient>,
    ) -> Scene {
        Scene {
            width: 160,
            height: 180,
            time_ms: 0,
            line_index: None,
            cmds: vec![Cmd::Glyph {
                rect: Rect::new(40.0, 20.0, 80.0, 120.0),
                ch,
                color: Color::rgb(0.0, 0.0, 0.0),
                layer: Layer::Text,
                size_px: 80.0,
                wipe,
                stroke_px: 0.0,
                gradient,
                orientation,
            }],
        }
    }

    /// Where the drawn pixels are: left, right, top and bottom (exclusive).
    fn ink_bounds(renderer: &mut Renderer, scene: &Scene) -> (u32, u32, u32, u32) {
        let pixels = renderer.render(scene);
        let (mut left, mut right) = (u32::MAX, 0);
        let (mut top, mut bottom) = (u32::MAX, 0);
        for (index, pixel) in pixels.chunks_exact(4).enumerate() {
            if pixel[3] > 0 {
                let x = index as u32 % scene.width;
                let y = index as u32 / scene.width;
                left = left.min(x);
                right = right.max(x + 1);
                top = top.min(y);
                bottom = bottom.max(y + 1);
            }
        }
        assert!(right > left && bottom > top, "something was drawn");
        (left, right, top, bottom)
    }

    /// Sum channel `channel` over drawn pixels, split at row `split`.
    fn split_sum(renderer: &mut Renderer, scene: &Scene, channel: usize, split: u32) -> (u32, u32) {
        let pixels = renderer.render(scene);
        let mut sums = [0u32; 2];
        for (index, pixel) in pixels.chunks_exact(4).enumerate() {
            if pixel[3] > 0 {
                let y = (index / scene.width as usize) as u32;
                sums[usize::from(y >= split)] += u32::from(pixel[channel]);
            }
        }
        (sums[0], sums[1])
    }

    #[test]
    fn a_vertical_wipe_lights_the_elapsed_side_from_the_top() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let sung = Color::rgb(1.0, 0.0, 0.0);
        for orientation in [
            GlyphOrientation::Vertical,
            GlyphOrientation::VerticalRotated,
        ] {
            let ch = if orientation == GlyphOrientation::VerticalRotated {
                'ー'
            } else {
                'M'
            };
            let scene = |boundary| {
                vertical_scene(
                    ch,
                    orientation,
                    Some(Wipe {
                        x: boundary,
                        feather: 0.0,
                        sung,
                    }),
                    None,
                )
            };
            // A boundary below the glyph lights all of it; one above leaves the
            // unsung colour. The boundary is a y coordinate for both forms.
            let (_, _, top, bottom) = ink_bounds(&mut renderer, &scene(10_000.0));
            let middle = (top + bottom) / 2;
            let (lit, _) = split_sum(&mut renderer, &scene(10_000.0), 2, u32::MAX);
            let (dark, _) = split_sum(&mut renderer, &scene(0.0), 2, u32::MAX);
            assert!(lit > dark * 2 + 100, "{orientation:?}: {lit} vs {dark}");
            // Through the middle, only the rows above the boundary are sung.
            let (above, below) = split_sum(&mut renderer, &scene(middle as f32), 2, middle);
            assert!(
                above > below * 2 + 100,
                "{orientation:?}: above {above}, below {below}"
            );
        }

        let plain = vertical_scene(
            'M',
            GlyphOrientation::Vertical,
            Some(Wipe {
                x: 10_000.0,
                feather: 0.0,
                sung,
            }),
            None,
        );
        let (_, _, top, bottom) = ink_bounds(&mut renderer, &plain);
        let middle = (top + bottom) as f32 * 0.5;
        let feathered = vertical_scene(
            'M',
            GlyphOrientation::Vertical,
            Some(Wipe {
                x: middle,
                feather: (bottom - top) as f32 * 0.8,
                sung,
            }),
            None,
        );
        let pixels = renderer.render(&feathered);
        let mut reds: Vec<u8> = pixels
            .chunks_exact(4)
            .filter(|pixel| pixel[3] > 0)
            .map(|pixel| pixel[2])
            .collect();
        reds.sort_unstable();
        reds.dedup();
        assert!(
            reds.len() > 10,
            "the soft band has intermediate reds: {}",
            reds.len()
        );
    }

    #[test]
    fn a_vertical_gradient_runs_down_the_column() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let red = Color::rgb(1.0, 0.0, 0.0);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let ramp = Gradient {
            from: red,
            to: blue,
            // Filled in below, once the glyph's drawn rows are known.
            x0: 0.0,
            x1: 1.0,
        };
        let mut scene = vertical_scene(
            'M',
            GlyphOrientation::Vertical,
            Some(Wipe {
                x: 1_000.0,
                feather: 0.0,
                sung: red,
            }),
            Some(ramp),
        );
        let (_, _, top, bottom) = ink_bounds(&mut renderer, &scene);
        let middle = (top + bottom) / 2;
        // These are y positions for a vertical glyph: its top is red and its
        // bottom is blue.
        if let Cmd::Glyph {
            gradient: Some(ramp),
            ..
        } = &mut scene.cmds[0]
        {
            ramp.x0 = top as f32;
            ramp.x1 = bottom as f32;
        }
        // BGRA: red is channel 2, blue is channel 0.
        let (red_top, red_bottom) = split_sum(&mut renderer, &scene, 2, middle);
        let (blue_top, blue_bottom) = split_sum(&mut renderer, &scene, 0, middle);
        assert!(
            red_top > red_bottom * 2 + 100,
            "{red_top} against {red_bottom}"
        );
        assert!(
            blue_bottom > blue_top * 2 + 100,
            "{blue_bottom} against {blue_top}"
        );

        // The same command with horizontal orientation samples by x: the left
        // side is red and the right side blue.
        let mut horizontal = scene.clone();
        if let Cmd::Glyph {
            orientation,
            gradient,
            ..
        } = &mut horizontal.cmds[0]
        {
            *orientation = GlyphOrientation::Horizontal;
            *gradient = Some(Gradient {
                from: red,
                to: blue,
                x0: 10.0,
                x1: 150.0,
            });
        }
        let pixels = renderer.render(&horizontal);
        let (mut left_red, mut right_red) = (0u32, 0u32);
        for (index, pixel) in pixels.chunks_exact(4).enumerate() {
            if pixel[3] > 0 {
                if index % 160 < 80 {
                    left_red += u32::from(pixel[2]);
                } else {
                    right_red += u32::from(pixel[2]);
                }
            }
        }
        assert!(
            left_red > right_red * 2 + 100,
            "{left_red} against {right_red}"
        );
    }

    #[test]
    fn vertical_punctuation_is_turned_clockwise_inside_its_cell() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let bounds = |renderer: &mut Renderer, orientation: GlyphOrientation| -> (u32, u32) {
            let scene = vertical_scene('ー', orientation, None, None);
            let pixels = renderer.render(&scene);
            let mut left = u32::MAX;
            let mut right = 0u32;
            let mut top = u32::MAX;
            let mut bottom = 0u32;
            for (index, pixel) in pixels.chunks_exact(4).enumerate() {
                if pixel[3] > 0 {
                    let x = index as u32 % scene.width;
                    let y = index as u32 / scene.width;
                    left = left.min(x);
                    right = right.max(x + 1);
                    top = top.min(y);
                    bottom = bottom.max(y + 1);
                }
            }
            assert!(right > left, "the glyph drew pixels");
            (right - left, bottom - top)
        };
        // Nothing has drawn yet, so both orientations get a fresh scene. The
        // mask cache keys rotation separately.
        let (wide, tall) = bounds(&mut renderer, GlyphOrientation::Horizontal);
        let (rotated_wide, rotated_tall) = bounds(&mut renderer, GlyphOrientation::VerticalRotated);
        assert!(
            wide > tall,
            "horizontal prolonged sound mark: {wide}x{tall}"
        );
        assert!(
            rotated_tall > rotated_wide,
            "vertical prolonged sound mark: {rotated_wide}x{rotated_tall}"
        );
        // Turning swaps the dimensions of the mask.
        assert!((rotated_wide as i32 - tall as i32).abs() <= 1);
        assert!((rotated_tall as i32 - wide as i32).abs() <= 1);
    }
}
