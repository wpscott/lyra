//! Spectrum bar drawing, shared by the OBS source and the demo.

use lyr_scene::{Color, Rect};

use crate::Canvas;

/// How the bars look.
#[derive(Debug, Clone, PartialEq)]
pub struct Bars {
    pub low: Color,
    pub high: Color,
    pub background: Option<Color>,
    pub sensitivity: f32,
    /// `0` grows from the bottom, `1` mirrors around the centre line.
    pub style: i64,
}

impl Default for Bars {
    fn default() -> Self {
        Self {
            low: Color::rgb(0.19, 0.62, 1.0),
            high: Color::rgb(1.0, 0.36, 0.62),
            background: Some(Color::rgba(0.03, 0.05, 0.09, 0.85)),
            sensitivity: 1.0,
            style: 0,
        }
    }
}

/// Paint `bands` across the whole canvas.
pub fn draw_bars(canvas: &mut Canvas, bands: &[f32], options: &Bars) {
    let width = canvas.width as f32;
    let height = canvas.height as f32;
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    if let Some(background) = options.background {
        canvas.fill_rect(Rect::new(0.0, 0.0, width, height), background);
    }

    let count = bands.len().max(1);
    let slot = width / count as f32;
    let gap = (slot * 0.18).clamp(0.5, 4.0);
    let bar_width = (slot - gap).max(0.5);

    for (index, level) in bands.iter().enumerate() {
        let level = (level * options.sensitivity).clamp(0.0, 1.0);
        if level <= 0.001 {
            continue;
        }
        let colour = Color::lerp(options.low, options.high, index as f32 / count as f32);
        let x = index as f32 * slot;
        let bar_height = level * height;
        let rect = if options.style == 1 {
            Rect::new(x, (height - bar_height) * 0.5, bar_width, bar_height)
        } else {
            Rect::new(x, height - bar_height, bar_width, bar_height)
        };
        canvas.fill_rect(rect, colour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered_pixels(canvas: &Canvas) -> usize {
        canvas.pixels.chunks_exact(4).filter(|p| p[3] > 0).count()
    }

    #[test]
    fn louder_bands_paint_more() {
        let mut quiet = Canvas::new(100, 100);
        draw_bars(
            &mut quiet,
            &[0.1; 10],
            &Bars {
                background: None,
                ..Bars::default()
            },
        );
        let mut loud = Canvas::new(100, 100);
        draw_bars(
            &mut loud,
            &[0.8; 10],
            &Bars {
                background: None,
                ..Bars::default()
            },
        );
        assert!(covered_pixels(&loud) > covered_pixels(&quiet) * 3);
    }

    #[test]
    fn silence_paints_nothing_without_a_panel() {
        let mut canvas = Canvas::new(100, 100);
        draw_bars(
            &mut canvas,
            &[0.0; 10],
            &Bars {
                background: None,
                ..Bars::default()
            },
        );
        assert_eq!(covered_pixels(&canvas), 0);
    }

    #[test]
    fn a_panel_fills_the_canvas() {
        let mut canvas = Canvas::new(100, 100);
        draw_bars(&mut canvas, &[0.0; 10], &Bars::default());
        assert_eq!(covered_pixels(&canvas), 100 * 100);
    }

    #[test]
    fn mirrored_bars_grow_from_the_middle() {
        let mut canvas = Canvas::new(100, 100);
        draw_bars(
            &mut canvas,
            &[0.5; 4],
            &Bars {
                background: None,
                style: 1,
                ..Bars::default()
            },
        );
        // The top and bottom rows stay clear; the middle is painted.
        let row_alpha = |y: usize| canvas.pixels[(y * 100) * 4 + 3];
        assert_eq!(row_alpha(0), 0);
        assert_eq!(row_alpha(50), 255);
    }

    #[test]
    fn sensitivity_scales_the_bars() {
        let mut normal = Canvas::new(100, 100);
        draw_bars(
            &mut normal,
            &[0.3; 8],
            &Bars {
                background: None,
                ..Bars::default()
            },
        );
        let mut boosted = Canvas::new(100, 100);
        draw_bars(
            &mut boosted,
            &[0.3; 8],
            &Bars {
                background: None,
                sensitivity: 2.0,
                ..Bars::default()
            },
        );
        assert!(covered_pixels(&boosted) > covered_pixels(&normal));
    }
}
