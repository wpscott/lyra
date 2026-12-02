//! Spectrum drawing, shared by the OBS source and the demo.
//!
//! Every style paints the same analysed bands; only the marks differ. Rects are
//! the only primitive the canvas offers, so a dot is a small diamond and a line
//! is a run of two-pixel columns interpolated between neighbouring bands.

use lyr_scene::{Color, Rect};

use crate::Canvas;

/// How the bands are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Bars growing from the bottom edge.
    Bars,
    /// Bars centred on the middle, growing both ways.
    Mirrored,
    /// Bars built from stacked blocks, like an LED meter.
    Segmented,
    /// Bars with a bright cap marking the peak of each band.
    Caps,
    /// A line joining the tops of the bands, with the area below it shaded.
    Line,
    /// A marker per band, floating at its level.
    Dots,
}

impl Style {
    /// The stored value is an integer so a settings file survives a reorder.
    pub const ALL: [Style; 6] = [
        Style::Bars,
        Style::Mirrored,
        Style::Segmented,
        Style::Caps,
        Style::Line,
        Style::Dots,
    ];

    pub fn from_index(value: i64) -> Style {
        match value {
            1 => Style::Mirrored,
            2 => Style::Segmented,
            3 => Style::Caps,
            4 => Style::Line,
            5 => Style::Dots,
            _ => Style::Bars,
        }
    }

    pub fn index(self) -> i64 {
        match self {
            Style::Bars => 0,
            Style::Mirrored => 1,
            Style::Segmented => 2,
            Style::Caps => 3,
            Style::Line => 4,
            Style::Dots => 5,
        }
    }

    /// The locale key holding this style's name.
    pub fn locale_key(self) -> &'static str {
        match self {
            Style::Bars => "SpectrumStyleBars",
            Style::Mirrored => "SpectrumStyleMirrored",
            Style::Segmented => "SpectrumStyleSegmented",
            Style::Caps => "SpectrumStyleCaps",
            Style::Line => "SpectrumStyleLine",
            Style::Dots => "SpectrumStyleDots",
        }
    }

    /// The English name, used when the locale has no entry.
    pub fn label(self) -> &'static str {
        match self {
            Style::Bars => "Bars",
            Style::Mirrored => "Mirrored",
            Style::Segmented => "Segmented",
            Style::Caps => "Caps",
            Style::Line => "Line",
            Style::Dots => "Dots",
        }
    }
}

/// How the bars look.
#[derive(Debug, Clone, PartialEq)]
pub struct Bars {
    pub low: Color,
    pub high: Color,
    pub background: Option<Color>,
    pub sensitivity: f32,
    pub style: Style,
}

impl Default for Bars {
    fn default() -> Self {
        Self {
            low: Color::rgb(0.19, 0.62, 1.0),
            high: Color::rgb(1.0, 0.36, 0.62),
            background: Some(Color::rgba(0.03, 0.05, 0.09, 0.85)),
            sensitivity: 1.0,
            style: Style::Bars,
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

    let levels: Vec<(usize, f32)> = bands
        .iter()
        .enumerate()
        .map(|(index, level)| (index, (level * options.sensitivity).clamp(0.0, 1.0)))
        .collect();
    let colour_at = |index: usize| -> Color {
        Color::lerp(options.low, options.high, index as f32 / count as f32)
    };

    if options.style == Style::Line {
        draw_line(canvas, &levels, count, slot, &colour_at);
        return;
    }

    for &(index, level) in &levels {
        if level <= 0.001 {
            continue;
        }
        let colour = colour_at(index);
        let x = index as f32 * slot;
        let column_height = level * height;
        let top = match options.style {
            Style::Mirrored => (height - column_height) * 0.5,
            _ => height - column_height,
        };

        match options.style {
            Style::Mirrored | Style::Bars => {
                canvas.fill_rect(Rect::new(x, top, bar_width, column_height), colour);
            }
            Style::Segmented => {
                // Blocks of a fixed height with a dark line between them, the
                // way a hardware meter reads.
                let block = (bar_width * 0.75).max(3.0);
                let gap_between = (block * 0.35).max(1.0);
                let mut y = height - (height - top) % (block + gap_between);
                while y > top {
                    canvas.fill_rect(Rect::new(x, y, bar_width, block), colour);
                    y -= block + gap_between;
                }
            }
            Style::Caps => {
                canvas.fill_rect(Rect::new(x, top, bar_width, column_height), colour);
                // A cap wider than the bar reads as a peak marker even at a
                // distance, where a one-pixel line would disappear.
                let inset = (bar_width * 0.15).min(2.0);
                let cap = Color::lerp(colour, Color::rgb(1.0, 1.0, 1.0), 0.55);
                canvas.fill_rect(
                    Rect::new(x - inset, top - 2.0, bar_width + inset * 2.0, 3.0),
                    cap,
                );
            }
            Style::Dots => {
                let size = (bar_width * 0.7).clamp(3.0, 14.0);
                let cx = x + (bar_width - size) * 0.5;
                let cy = top + column_height * 0.5 - size * 0.5;
                // Two crossed rects make a diamond, which reads as a dot.
                canvas.fill_rect(Rect::new(cx + size * 0.25, cy, size * 0.5, size), colour);
                canvas.fill_rect(Rect::new(cx, cy + size * 0.25, size, size * 0.5), colour);
            }
            Style::Line => unreachable!("handled above"),
        }
    }
}

/// A two-pixel line through the band tops, with a faint fill beneath it.
fn draw_line(
    canvas: &mut Canvas,
    levels: &[(usize, f32)],
    count: usize,
    slot: f32,
    colour_at: &dyn Fn(usize) -> Color,
) {
    let width = canvas.width as f32;
    let height = canvas.height as f32;

    // Shade the area under the curve first, so the line sits on top.
    for &(index, level) in levels {
        if level <= 0.001 {
            continue;
        }
        let top = height - level * height;
        let shade = colour_at(index).with_alpha(0.22);
        canvas.fill_rect(
            Rect::new(index as f32 * slot, top, slot, height - top),
            shade,
        );
    }

    // Then the curve: every column samples the level of the band that owns it,
    // interpolating towards the next band so the joins are not visible.
    let mut x = 0.0;
    while x < width {
        let position = x / slot;
        let index = (position as usize).min(count - 1);
        let fraction = (position - index as f32).clamp(0.0, 1.0);
        let current = levels[index].1;
        let next = levels
            .get(index + 1)
            .map(|(_, level)| *level)
            .unwrap_or(current);
        let level = current + (next - current) * fraction;
        if level <= 0.001 {
            x += 1.0;
            continue;
        }
        let top = height - level * height;
        canvas.fill_rect(Rect::new(x, top - 1.0, 1.0, 2.0), colour_at(index));
        x += 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered_pixels(canvas: &Canvas) -> usize {
        canvas.pixels.chunks_exact(4).filter(|p| p[3] > 0).count()
    }

    fn painted(style: Style, bands: &[f32], width: u32, height: u32) -> Canvas {
        let mut canvas = Canvas::new(width, height);
        draw_bars(
            &mut canvas,
            bands,
            &Bars {
                background: None,
                style,
                ..Bars::default()
            },
        );
        canvas
    }

    #[test]
    fn louder_bands_paint_more() {
        let quiet = painted(Style::Bars, &[0.1; 10], 100, 100);
        let loud = painted(Style::Bars, &[0.8; 10], 100, 100);
        assert!(covered_pixels(&loud) > covered_pixels(&quiet) * 3);
    }

    #[test]
    fn silence_paints_nothing_without_a_panel() {
        for style in Style::ALL {
            let canvas = painted(style, &[0.0; 10], 100, 100);
            assert_eq!(covered_pixels(&canvas), 0, "{style:?} painted silence");
        }
    }

    #[test]
    fn a_panel_fills_the_canvas() {
        let mut canvas = Canvas::new(100, 100);
        draw_bars(&mut canvas, &[0.0; 10], &Bars::default());
        assert_eq!(covered_pixels(&canvas), 100 * 100);
    }

    #[test]
    fn mirrored_bars_grow_from_the_middle() {
        let canvas = painted(Style::Mirrored, &[0.5; 4], 100, 100);
        let row_alpha = |y: usize| canvas.pixels[(y * 100) * 4 + 3];
        assert_eq!(row_alpha(0), 0);
        assert_eq!(row_alpha(50), 255);
    }

    #[test]
    fn every_style_paints_a_running_meter() {
        let bands = [0.15, 0.45, 0.75, 0.95, 0.6, 0.3, 0.1, 0.05];
        for style in Style::ALL {
            let canvas = painted(style, &bands, 200, 100);
            let covered = covered_pixels(&canvas);
            assert!(covered > 200, "{style:?} painted almost nothing");
            assert!(covered < 200 * 100, "{style:?} painted the whole frame");
        }
    }

    #[test]
    fn segmented_leaves_gaps_inside_a_bar() {
        let bars = painted(Style::Bars, &[1.0; 4], 100, 100);
        let segmented = painted(Style::Segmented, &[1.0; 4], 100, 100);
        assert!(
            covered_pixels(&segmented) < covered_pixels(&bars),
            "the blocks leave dark lines between them"
        );
    }

    #[test]
    fn a_line_shades_the_area_under_the_curve() {
        let bands = [0.9; 6];
        let line = painted(Style::Line, &bands, 120, 80);
        let bars = painted(Style::Bars, &bands, 120, 80);
        let opaque = |canvas: &Canvas| {
            canvas
                .pixels
                .chunks_exact(4)
                .filter(|pixel| pixel[3] >= 128)
                .count()
        };
        assert!(
            opaque(&line) < opaque(&bars),
            "the curve is a line, not a solid bar"
        );
        assert!(
            covered_pixels(&line) > opaque(&line),
            "the shade is translucent"
        );
    }

    #[test]
    fn a_line_follows_the_band_levels() {
        // One loud band at the end lifts the right-hand side of the curve.
        let bands = [0.1, 0.1, 0.1, 0.1, 0.1, 0.9];
        let canvas = painted(Style::Line, &bands, 120, 80);
        let first_top = (0..80)
            .find(|&y| canvas.pixels[(y * 120) * 4 + 3] > 0)
            .expect("something is painted");
        let last_top = (0..80)
            .find(|&y| canvas.pixels[(y * 120 + 119) * 4 + 3] > 0)
            .expect("something is painted");
        assert!(
            last_top < first_top,
            "the curve rises towards the loud band"
        );
    }

    #[test]
    fn dots_leave_room_between_bands() {
        let canvas = painted(Style::Dots, &[0.5; 8], 160, 80);
        let mut painted_columns = 0;
        for x in 0..160usize {
            let painted = (0..80).any(|y| canvas.pixels[(y * 160 + x) * 4 + 3] > 0);
            if painted {
                painted_columns += 1;
            }
        }
        assert!(painted_columns > 0);
        assert!(
            painted_columns < 160,
            "the gaps between dots stay clear, got {painted_columns}"
        );
    }

    #[test]
    fn styles_round_trip_through_their_stored_value() {
        for style in Style::ALL {
            assert_eq!(Style::from_index(style.index()), style);
        }
        assert_eq!(
            Style::from_index(99),
            Style::Bars,
            "unknown values fall back"
        );
    }

    #[test]
    fn sensitivity_scales_the_bars() {
        let normal = painted(Style::Bars, &[0.3; 8], 100, 100);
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
