//! Album artwork backdrop: decode, blur, cover-fit into the canvas.
//!
//! The expensive work happens once per track, not per frame. The composition is
//! downscaled by [`DOWNSCALE`] while blurring, which makes a wide radius cheap,
//! then upscaled once into the canvas-sized cache. Blurring at full resolution
//! would cost more than the rest of the frame put together.

use crate::Canvas;

/// Backdrop work is done at this fraction of the canvas size.
const DOWNSCALE: u32 = 4;

/// A decoded image in straight RGBA.
#[derive(Debug, Clone)]
pub struct Artwork {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Artwork {
    pub fn is_empty(&self) -> bool {
        self.width == 0
            || self.height == 0
            || self.rgba.len() < (self.width * self.height * 4) as usize
    }
}

/// Decode PNG or JPEG bytes. Returns `None` for anything unrecognised.
pub fn decode(bytes: &[u8]) -> Option<Artwork> {
    let image = image::load_from_memory(bytes).ok()?;
    let rgba = image.to_rgba8();
    Some(Artwork {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

/// How a source image is cropped to fill a destination of a different aspect.
///
/// Returns `(src_x, src_y, src_w, src_h)` in source pixels, centred.
pub fn cover_crop(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> (f32, f32, f32, f32) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return (0.0, 0.0, src_w.max(1) as f32, src_h.max(1) as f32);
    }
    let src_aspect = src_w as f32 / src_h as f32;
    let dst_aspect = dst_w as f32 / dst_h as f32;
    if src_aspect > dst_aspect {
        // Wider than the destination: trim the sides.
        let crop_w = src_h as f32 * dst_aspect;
        ((src_w as f32 - crop_w) * 0.5, 0.0, crop_w, src_h as f32)
    } else {
        let crop_h = src_w as f32 / dst_aspect;
        (0.0, (src_h as f32 - crop_h) * 0.5, src_w as f32, crop_h)
    }
}

/// Sample an RGBA image with bilinear filtering and a cover crop.
fn sample_cover(art: &Artwork, crop: (f32, f32, f32, f32), u: f32, v: f32) -> [f32; 3] {
    let (cx, cy, cw, ch) = crop;
    let x = (cx + u * cw).clamp(0.0, art.width.saturating_sub(1) as f32);
    let y = (cy + v * ch).clamp(0.0, art.height.saturating_sub(1) as f32);
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(art.width - 1);
    let y1 = (y0 + 1).min(art.height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;

    let at = |px: u32, py: u32| -> [f32; 3] {
        let index = ((py * art.width + px) * 4) as usize;
        [
            art.rgba[index] as f32,
            art.rgba[index + 1] as f32,
            art.rgba[index + 2] as f32,
        ]
    };
    let a = at(x0, y0);
    let b = at(x1, y0);
    let c = at(x0, y1);
    let d = at(x1, y1);
    [
        (a[0] * (1.0 - fx) + b[0] * fx) * (1.0 - fy) + (c[0] * (1.0 - fx) + d[0] * fx) * fy,
        (a[1] * (1.0 - fx) + b[1] * fx) * (1.0 - fy) + (c[1] * (1.0 - fx) + d[1] * fx) * fy,
        (a[2] * (1.0 - fx) + b[2] * fx) * (1.0 - fy) + (c[2] * (1.0 - fx) + d[2] * fx) * fy,
    ]
}

/// One box-blur pass over a BGRA buffer, separable, using a running sum.
fn box_blur_pass(
    src: &[u8],
    dst: &mut [u8],
    width: u32,
    height: u32,
    radius: u32,
    horizontal: bool,
) {
    let (w, h) = (width as i32, height as i32);
    let r = radius as i32;
    let norm = 1.0 / (2 * r + 1) as f32;

    if horizontal {
        for y in 0..h {
            let row = (y * w) as usize * 4;
            let mut sum = [0f32; 3];
            for i in -r..=r {
                let x = i.clamp(0, w - 1);
                let p = row + x as usize * 4;
                sum[0] += src[p] as f32;
                sum[1] += src[p + 1] as f32;
                sum[2] += src[p + 2] as f32;
            }
            for x in 0..w {
                let p = row + x as usize * 4;
                dst[p] = (sum[0] * norm) as u8;
                dst[p + 1] = (sum[1] * norm) as u8;
                dst[p + 2] = (sum[2] * norm) as u8;
                dst[p + 3] = 255;

                let add = (x + r + 1).clamp(0, w - 1) as usize * 4;
                let sub = (x - r).clamp(0, w - 1) as usize * 4;
                sum[0] += src[row + add] as f32 - src[row + sub] as f32;
                sum[1] += src[row + add + 1] as f32 - src[row + sub + 1] as f32;
                sum[2] += src[row + add + 2] as f32 - src[row + sub + 2] as f32;
            }
        }
    } else {
        for x in 0..w {
            let column = x as usize * 4;
            let mut sum = [0f32; 3];
            for i in -r..=r {
                let y = i.clamp(0, h - 1);
                let p = (y * w) as usize * 4 + column;
                sum[0] += src[p] as f32;
                sum[1] += src[p + 1] as f32;
                sum[2] += src[p + 2] as f32;
            }
            for y in 0..h {
                let p = (y * w) as usize * 4 + column;
                dst[p] = (sum[0] * norm) as u8;
                dst[p + 1] = (sum[1] * norm) as u8;
                dst[p + 2] = (sum[2] * norm) as u8;
                dst[p + 3] = 255;

                let add = (y + r + 1).clamp(0, h - 1) as usize * 4;
                let sub = (y - r).clamp(0, h - 1) as usize * 4;
                let add_p = add + column;
                let sub_p = sub + column;
                sum[0] += src[add_p] as f32 - src[sub_p] as f32;
                sum[1] += src[add_p + 1] as f32 - src[sub_p + 1] as f32;
                sum[2] += src[add_p + 2] as f32 - src[sub_p + 2] as f32;
            }
        }
    }
}

/// Three box passes, which is visually close to a Gaussian.
pub fn blur_bgra(pixels: &mut [u8], width: u32, height: u32, radius: u32) {
    if radius == 0 || width == 0 || height == 0 {
        return;
    }
    let mut scratch = pixels.to_vec();
    for _ in 0..3 {
        box_blur_pass(pixels, &mut scratch, width, height, radius, true);
        box_blur_pass(&scratch, pixels, width, height, radius, false);
    }
}

/// Compose a cover-fit, blurred and scrimmed backdrop at canvas size.
///
/// `blur_px` is in canvas pixels; `scrim` darkens the result in `0.0..=1.0` and
/// also fades the top and bottom edges so the text always has contrast.
pub fn compose(art: &Artwork, width: u32, height: u32, blur_px: f32, scrim: f32) -> Vec<u8> {
    let width = width.max(1);
    let height = height.max(1);
    let mut out = vec![0u8; (width * height * 4) as usize];
    if art.is_empty() || width < 2 || height < 2 {
        return out;
    }

    let small_w = (width / DOWNSCALE).max(8);
    let small_h = (height / DOWNSCALE).max(8);
    let crop = cover_crop(art.width, art.height, small_w, small_h);

    // Cover-fit into the small buffer.
    let mut small = vec![0u8; (small_w * small_h * 4) as usize];
    for y in 0..small_h {
        let v = (y as f32 + 0.5) / small_h as f32;
        for x in 0..small_w {
            let u = (x as f32 + 0.5) / small_w as f32;
            let rgb = sample_cover(art, crop, u, v);
            let p = ((y * small_w + x) * 4) as usize;
            small[p] = rgb[2] as u8;
            small[p + 1] = rgb[1] as u8;
            small[p + 2] = rgb[0] as u8;
            small[p + 3] = 255;
        }
    }

    let radius = (blur_px / DOWNSCALE as f32).round().max(0.0) as u32;
    blur_bgra(&mut small, small_w, small_h, radius);

    // Upscale with bilinear filtering, applying the scrim and edge fade.
    let scrim = scrim.clamp(0.0, 1.0);
    for y in 0..height {
        let v = (y as f32 / (height - 1) as f32) * (small_h - 1) as f32;
        let y0 = v.floor() as u32;
        let y1 = (y0 + 1).min(small_h - 1);
        let fy = v - y0 as f32;
        // Stronger darkening near the top and bottom keeps the outer lines legible.
        let edge = (2.0 * (y as f32 / height as f32 - 0.5)).abs();
        let fade = 1.0 - (1.0 - edge).powi(2) * 0.25;
        let darken = (1.0 - scrim) * fade;
        for x in 0..width {
            let u = (x as f32 / (width - 1) as f32) * (small_w - 1) as f32;
            let x0 = u.floor() as u32;
            let x1 = (x0 + 1).min(small_w - 1);
            let fx = u - x0 as f32;

            let mut rgb = [0f32; 3];
            for (i, slot) in rgb.iter_mut().enumerate() {
                let p00 = ((y0 * small_w + x0) * 4) as usize + i;
                let p10 = ((y0 * small_w + x1) * 4) as usize + i;
                let p01 = ((y1 * small_w + x0) * 4) as usize + i;
                let p11 = ((y1 * small_w + x1) * 4) as usize + i;
                let top = small[p00] as f32 * (1.0 - fx) + small[p10] as f32 * fx;
                let bottom = small[p01] as f32 * (1.0 - fx) + small[p11] as f32 * fx;
                *slot = (top * (1.0 - fy) + bottom * fy) * darken;
            }

            let p = ((y * width + x) * 4) as usize;
            out[p] = rgb[0].clamp(0.0, 255.0) as u8;
            out[p + 1] = rgb[1].clamp(0.0, 255.0) as u8;
            out[p + 2] = rgb[2].clamp(0.0, 255.0) as u8;
            out[p + 3] = 255;
        }
    }

    out
}

/// Copy a window out of a larger BGRA image onto the canvas.
///
/// The backdrop is composed with an overscan margin so a slow drift can move
/// the window without exposing an edge.
pub fn blit_window(
    canvas: &mut Canvas,
    bg: &[u8],
    bg_width: u32,
    offset_x: u32,
    offset_y: u32,
    opacity: f32,
) {
    let alpha = opacity.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let (width, height) = (canvas.width, canvas.height);
    let row_pixels = width as usize;
    let bg_stride = bg_width as usize;
    if bg_width < width || bg.len() < (bg_stride * (offset_y as usize + height as usize) * 4) {
        return;
    }
    for y in 0..height as usize {
        let source = ((offset_y as usize + y) * bg_stride + offset_x as usize) * 4;
        let target = y * row_pixels * 4;
        let row = &bg[source..source + row_pixels * 4];
        let destination = &mut canvas.pixels[target..target + row_pixels * 4];
        if alpha >= 1.0 {
            destination.copy_from_slice(row);
        } else {
            for (dst, src) in destination.chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                for channel in 0..4 {
                    dst[channel] = (src[channel] as f32 * alpha) as u8;
                }
            }
        }
    }
}

/// Most saturated hue in the image, lifted until it reads as text on a dark
/// backdrop.
///
/// Buckets the pixels by hue and weights each bucket by saturation and
/// brightness, so a large washed-out area cannot beat a small vivid one.
pub fn accent(art: &Artwork) -> Option<lyra_scene::Color> {
    use lyra_scene::Color;

    const BINS: usize = 12;
    const STEP: usize = 5;
    let mut weight = [0f32; BINS];
    let mut sums = [[0f32; 3]; BINS];
    let mut counts = [0u32; BINS];

    for px in art.rgba.chunks_exact(4).step_by(STEP) {
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let saturation = if max > 0.0 { (max - min) / max } else { 0.0 };
        if saturation < 0.25 || max < 0.12 {
            continue;
        }
        let bin = ((hue_degrees(r, g, b) / (360.0 / BINS as f32)) as usize).min(BINS - 1);
        weight[bin] += saturation * max;
        sums[bin][0] += r;
        sums[bin][1] += g;
        sums[bin][2] += b;
        counts[bin] += 1;
    }

    let (best, _) = weight
        .iter()
        .enumerate()
        .filter(|(index, value)| **value > 0.0 && counts[*index] > 0)
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;

    let n = counts[best] as f32;
    let mut colour = Color::rgb(sums[best][0] / n, sums[best][1] / n, sums[best][2] / n);

    // Lift towards full brightness while keeping the hue readable.
    let peak = colour.r.max(colour.g).max(colour.b);
    if peak > 0.0 && peak < 0.92 {
        let scale = 0.92 / peak;
        colour = Color::rgb(colour.r * scale, colour.g * scale, colour.b * scale);
    }
    Some(colour)
}

/// Hue in degrees, `0..360`.
fn hue_degrees(r: f32, g: f32, b: f32) -> f32 {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    if delta <= 0.0 {
        return 0.0;
    }
    let hue = if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    hue * 60.0
}

/// Blit an opaque BGRA image onto a canvas with a constant opacity.
pub fn blit_opaque(canvas: &mut Canvas, bg: &[u8], opacity: f32) {
    let alpha = opacity.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let len = canvas.pixels.len().min(bg.len());
    for i in (0..len).step_by(4) {
        if alpha >= 1.0 {
            canvas.pixels[i..i + 4].copy_from_slice(&bg[i..i + 4]);
        } else {
            for c in 0..3 {
                canvas.pixels[i + c] = (bg[i + c] as f32 * alpha) as u8;
            }
            canvas.pixels[i + 3] = (255.0 * alpha) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(width: u32, height: u32) -> Artwork {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(&[
                    (x * 255 / width.max(1)) as u8,
                    (y * 255 / height.max(1)) as u8,
                    128,
                    255,
                ]);
            }
        }
        Artwork {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn cover_crop_trims_the_wider_side() {
        let (x, y, w, h) = cover_crop(1000, 500, 100, 100);
        assert!(x > 0.0 && y == 0.0);
        assert!((w - h).abs() < 0.001, "square crop from a wide image");
    }

    #[test]
    fn cover_crop_trims_the_taller_side() {
        let (x, y, w, h) = cover_crop(500, 1000, 100, 100);
        assert_eq!(x, 0.0);
        assert!(y > 0.0);
        assert!((w - h).abs() < 0.001);
    }

    #[test]
    fn compose_fills_the_canvas() {
        let art = gradient(64, 64);
        let out = compose(&art, 80, 40, 0.0, 0.0);
        assert_eq!(out.len(), 80 * 40 * 4);
        assert!(out.iter().any(|b| *b > 0));
        // Every pixel must be opaque: the backdrop is not a window shape.
        assert!(out.chunks_exact(4).all(|p| p[3] == 255));
    }

    fn checkerboard(width: u32, height: u32, cell: u32) -> Artwork {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let on = ((x / cell) + (y / cell)) % 2 == 0;
                let value = if on { 255 } else { 0 };
                rgba.extend_from_slice(&[value, value, value, 255]);
            }
        }
        Artwork {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn blur_reduces_edge_energy() {
        // A checkerboard is high frequency; a gradient would survive a blur
        // almost unchanged and prove nothing.
        let art = checkerboard(64, 64, 8);
        let sharp = compose(&art, 120, 60, 0.0, 0.0);
        let soft = compose(&art, 120, 60, 16.0, 0.0);
        let edge = |data: &[u8]| -> u64 {
            let mut total = 0u64;
            for y in 0..60usize {
                for x in 1..120usize {
                    let a = (y * 120 + x) * 4 + 2;
                    let b = (y * 120 + x - 1) * 4 + 2;
                    total += (data[a] as i32 - data[b] as i32).unsigned_abs() as u64;
                }
            }
            total
        };
        let (sharp_edge, soft_edge) = (edge(&sharp), edge(&soft));
        assert!(
            soft_edge * 2 < sharp_edge,
            "blur should at least halve edge energy, got {sharp_edge} -> {soft_edge}"
        );
    }

    #[test]
    fn scrim_darkens() {
        let art = gradient(40, 40);
        let bright = compose(&art, 40, 40, 0.0, 0.0);
        let dark = compose(&art, 40, 40, 0.0, 0.8);
        let total = |data: &[u8]| data.chunks_exact(4).map(|p| p[2] as u64).sum::<u64>();
        assert!(total(&dark) < total(&bright));
    }

    #[test]
    fn empty_artwork_is_transparent() {
        let empty = Artwork {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
        let out = compose(&empty, 10, 10, 4.0, 0.5);
        assert_eq!(out.len(), 400);
        assert!(out.iter().all(|b| *b == 0));
    }

    #[test]
    fn decode_rejects_garbage() {
        assert!(decode(b"not an image").is_none());
    }

    #[test]
    fn decode_accepts_a_png() {
        // Encode with our own writer, decode with the image crate: this also
        // checks the PNG encoder against an independent decoder.
        let rgba = [255u8, 0, 0, 255].repeat(4);
        let png = crate::png::encode(2, 2, &rgba);
        let art = decode(&png).expect("decodes");
        assert_eq!((art.width, art.height), (2, 2));
        assert_eq!(&art.rgba[..4], &[255, 0, 0, 255]);
    }

    fn solid(r: u8, g: u8, b: u8, pixels: u32) -> Artwork {
        let rgba = [r, g, b, 255].repeat(pixels as usize);
        Artwork {
            width: pixels,
            height: 1,
            rgba,
        }
    }

    #[test]
    fn accent_finds_a_vivid_colour() {
        let art = solid(200, 30, 40, 400);
        let accent = accent(&art).expect("red is vivid");
        assert!(
            accent.r > accent.g && accent.r > accent.b,
            "stays red: {accent:?}"
        );
        assert!(accent.r >= 0.9, "lifted for text: {accent:?}");
    }

    #[test]
    fn accent_ignores_grey() {
        let art = solid(128, 128, 128, 400);
        assert!(accent(&art).is_none());
    }

    #[test]
    fn accent_prefers_the_saturated_patch() {
        // Two thirds grey-blue wash, one third vivid green.
        let mut rgba = Vec::new();
        for _ in 0..200 {
            rgba.extend_from_slice(&[90, 110, 130, 255]);
        }
        for _ in 0..100 {
            rgba.extend_from_slice(&[20, 220, 40, 255]);
        }
        let art = Artwork {
            width: 300,
            height: 1,
            rgba,
        };
        let accent = accent(&art).expect("green wins");
        assert!(accent.g > accent.r && accent.g > accent.b, "{accent:?}");
    }
}
