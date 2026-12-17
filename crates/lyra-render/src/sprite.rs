//! The pictures of a style package, and how they get onto the canvas.
//!
//! A picture is kept the way the canvas keeps its pixels, with the colours already
//! multiplied by the alpha. Scaling mixes neighbouring pixels, and only that way
//! does a pixel nobody can see add nothing to the mix.
//!
//! It is also kept in halves of halves. A picture that is drawn small is taken from
//! the copy that is nearest to the size, where every pixel still counts. Reading a
//! few pixels of the large one and skipping the rest would make thin lines break up.

use lyra_scene::{Rect, SpritePose};

use crate::{artwork, Canvas};

/// A decoded picture, ready to be drawn at any size.
pub struct Sprite {
    /// The picture itself, then each copy half as large as the one before.
    levels: Vec<Level>,
}

/// Premultiplied BGRA, like the canvas.
struct Level {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
}

impl Sprite {
    /// Decode PNG or JPEG bytes. Returns `None` for anything unrecognised.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let picture = artwork::decode(bytes)?;
        if picture.is_empty() {
            return None;
        }
        let premultiplied = |px: &[u8]| {
            let alpha = u32::from(px[3]);
            let channel = |value: u8| ((u32::from(value) * alpha + 127) / 255) as u8;
            [channel(px[2]), channel(px[1]), channel(px[0]), px[3]]
        };
        let mut level = Level {
            width: picture.width as usize,
            height: picture.height as usize,
            pixels: picture.rgba.chunks_exact(4).map(premultiplied).collect(),
        };
        let mut levels = Vec::new();
        while level.width > 1 || level.height > 1 {
            let half = level.half();
            levels.push(std::mem::replace(&mut level, half));
        }
        levels.push(level);
        Some(Self { levels })
    }

    /// The smallest copy that still has a pixel for every pixel of this size.
    fn level_for(&self, width: f64, height: f64) -> &Level {
        self.levels
            .iter()
            .rev()
            .find(|level| level.width as f64 >= width && level.height as f64 >= height)
            .unwrap_or(&self.levels[0])
    }
}

impl Level {
    /// The same picture at half the size. An odd last pixel stands for itself.
    fn half(&self) -> Self {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let right = (x * 2 + 1).min(self.width - 1);
                let below = (y * 2 + 1).min(self.height - 1);
                let four = [
                    self.at(x * 2, y * 2),
                    self.at(right, y * 2),
                    self.at(x * 2, below),
                    self.at(right, below),
                ];
                pixels.push(std::array::from_fn(|channel| {
                    let sum: u32 = four.iter().map(|px| u32::from(px[channel])).sum();
                    ((sum + 2) / 4) as u8
                }));
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    fn at(&self, x: usize, y: usize) -> [u8; 4] {
        self.pixels[y * self.width + x]
    }
}

/// A pixel of the canvas along one side of a picture.
struct Place {
    pixel: usize,
    /// The two pixels of the picture it lies between, and how far it is on the way
    /// to the second.
    first: usize,
    second: usize,
    share: f32,
}

/// Where the canvas shows a side that starts at `from` and is `length` long there.
///
/// Both are whole numbers, of any size: only what the canvas has room for counts.
fn places(from: f64, length: f64, side: usize, canvas: u32) -> Vec<Place> {
    let canvas = f64::from(canvas);
    let shown = from.clamp(0.0, canvas) as usize..(from + length).clamp(0.0, canvas) as usize;
    let last = side - 1;
    let place = |pixel: usize| {
        // Measured from centre to centre.
        let at = (pixel as f64 - from + 0.5) * side as f64 / length - 0.5;
        let at = at.clamp(0.0, last as f64);
        let first = at as usize;
        Place {
            pixel,
            first,
            second: (first + 1).min(last),
            share: (at - first as f64) as f32,
        }
    };
    shown.map(place).collect()
}

impl Canvas {
    /// Inverse-map pixel centres inside the clipped, rotated bounding box.
    /// Motion samples subpixel positions between frames, so slow rotations and
    /// pulses stay smooth.
    pub(crate) fn blit_transformed(
        &mut self,
        sprite: &Sprite,
        rect: Rect,
        at: (f32, f32),
        opacity: f32,
        pose: SpritePose,
    ) {
        if !(opacity > 0.0 && pose.scale > 0.0) {
            return;
        }
        let own = &sprite.levels[0];
        let axis = |start: f32, size: f32, native: usize, anchor: f32, pivot: f32| {
            if size > 0.0 {
                (start + size * pivot, size * pose.scale)
            } else {
                (
                    start + native as f32 * (pivot - anchor),
                    native as f32 * pose.scale,
                )
            }
        };
        let (cx, w) = axis(rect.x, rect.w, own.width, at.0, pose.pivot.0);
        let (cy, h) = axis(rect.y, rect.h, own.height, at.1, pose.pivot.1);
        let (sin, cos) = pose.radians.sin_cos();
        let dx = w * (0.5 - pose.pivot.0);
        let dy = h * (0.5 - pose.pivot.1);
        let mx = cx + dx * cos - dy * sin;
        let my = cy + dx * sin + dy * cos;
        let extent = |center: f32, span: f32, limit: u32| {
            let half = 0.5 * span + 1.0;
            (center - half).floor().clamp(0.0, limit as f32) as usize
                ..(center + half).ceil().clamp(0.0, limit as f32) as usize
        };
        let cols = extent(mx, w * cos.abs() + h * sin.abs(), self.width);
        let rows = extent(my, w * sin.abs() + h * cos.abs(), self.height);
        let level = sprite.level_for(w as f64, h as f64);
        let sx = level.width as f32 / w;
        let sy = level.height as f32 / h;
        let opacity = opacity.min(1.0);
        for y in rows {
            let dy = y as f32 + 0.5 - my;
            for x in cols.clone() {
                let dx = x as f32 + 0.5 - mx;
                let u = (dx * cos + dy * sin + 0.5 * w) * sx - 0.5;
                let v = (dy * cos - dx * sin + 0.5 * h) * sy - 0.5;
                if !(u > -1.0 && v > -1.0 && u < level.width as f32 && v < level.height as f32) {
                    continue;
                }
                let (i, j) = (u.floor() as isize, v.floor() as isize);
                let (a, b) = (u - i as f32, v - j as f32);
                let sample = |x: isize, y: isize| {
                    if (x as usize) < level.width && (y as usize) < level.height {
                        level.at(x as usize, y as usize)
                    } else {
                        [0; 4]
                    }
                };
                let (p, q, r, s) = (
                    sample(i, j),
                    sample(i + 1, j),
                    sample(i, j + 1),
                    sample(i + 1, j + 1),
                );
                let blend = |k: usize| {
                    let top = p[k] as f32 * (1.0 - a) + q[k] as f32 * a;
                    let bottom = r[k] as f32 * (1.0 - a) + s[k] as f32 * a;
                    (top * (1.0 - b) + bottom * b) * opacity
                };
                let alpha = blend(3);
                if alpha == 0.0 {
                    continue;
                }
                let offset = (y * self.width as usize + x) * 4;
                for (k, under) in self.pixels[offset..offset + 4].iter_mut().enumerate() {
                    let over = if k == 3 {
                        alpha
                    } else {
                        (blend(k) * pose.brightness).min(alpha)
                    };
                    *under = (over + f32::from(*under) * (1.0 - alpha / 255.0) + 0.5) as u8;
                }
            }
        }
    }

    /// Draw a picture, scaled to `rect`, with its alpha multiplied by `opacity`.
    ///
    /// A zero width or height means the picture's own, and the corner of `rect` marks
    /// the point `at` of the picture there. At its own size a picture is copied as it
    /// is.
    pub fn blit_sprite(&mut self, sprite: &Sprite, rect: Rect, at: (f32, f32), opacity: f32) {
        let opacity = opacity.clamp(0.0, 1.0);
        let own = &sprite.levels[0];
        let side = |from: f32, length: f32, own: usize, at: f32| {
            if length > 0.0 {
                (f64::from(from.round()), f64::from(length.round()))
            } else {
                let own = own as f64;
                ((f64::from(from) - own * f64::from(at)).round(), own)
            }
        };
        let (left, width) = side(rect.x, rect.w, own.width, at.0);
        let (top, height) = side(rect.y, rect.h, own.height, at.1);
        if opacity == 0.0 || opacity.is_nan() || width == 0.0 || height == 0.0 {
            return;
        }

        let level = sprite.level_for(width, height);
        let columns = places(left, width, level.width, self.width);
        let stride = self.width as usize * 4;
        for y in places(top, height, level.height, self.height) {
            let row = &mut self.pixels[y.pixel * stride..][..stride];
            for x in &columns {
                let corners = [
                    (
                        level.at(x.first, y.first),
                        (1.0 - x.share) * (1.0 - y.share),
                    ),
                    (level.at(x.second, y.first), x.share * (1.0 - y.share)),
                    (level.at(x.first, y.second), (1.0 - x.share) * y.share),
                    (level.at(x.second, y.second), x.share * y.share),
                ];
                let over: [f32; 4] = std::array::from_fn(|channel| {
                    let mixed = corners
                        .iter()
                        .map(|(px, share)| f32::from(px[channel]) * share);
                    mixed.sum::<f32>() * opacity
                });
                let through = 1.0 - over[3] / 255.0;
                for (under, over) in row[x.pixel * 4..][..4].iter_mut().zip(over) {
                    *under = (over + f32::from(*under) * through + 0.5) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_keeps_the_pivot_and_gain_preserves_premultiplied_alpha() {
        let png = crate::png::encode(2, 1, &[200, 0, 0, 128, 0, 100, 0, 255]);
        let sprite = Sprite::decode(&png).unwrap();
        let mut canvas = Canvas::new(3, 3);
        let rect = Rect::new(1.0, 1.0, 2.0, 1.0);
        let pose = SpritePose {
            pivot: (0.25, 0.5),
            radians: std::f32::consts::FRAC_PI_2,
            scale: 1.0,
            brightness: 2.0,
        };
        canvas.blit_transformed(&sprite, rect, (0.0, 0.0), 0.5, pose);
        assert_eq!(&canvas.pixels[16..20], &[0, 0, 64, 64]);
        assert_eq!(&canvas.pixels[28..32], &[0, 100, 0, 128]);
        assert_eq!(&canvas.pixels[20..24], &[0; 4]);
    }
}
