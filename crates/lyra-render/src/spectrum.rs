//! Spectrum drawing, shared by the OBS source and the demo.
//!
//! Every style paints the same analysed bands; only the marks differ. Rects are
//! the only primitive the canvas offers, so a dot is a small diamond and a line
//! is a run of two-pixel columns interpolated between neighbouring bands.

use lyra_scene::{Color, Rect};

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
    /// Spokes around a circle, the way a radial analyser draws them.
    Radial,
    /// Time running down the frame, frequency across it.
    Waterfall,
    /// Offset history ridges, one per past frame.
    Ridgeline,
}

impl Style {
    /// The stored value is an integer so a settings file survives a reorder.
    pub const ALL: [Style; 9] = [
        Style::Bars,
        Style::Mirrored,
        Style::Segmented,
        Style::Caps,
        Style::Line,
        Style::Dots,
        Style::Radial,
        Style::Waterfall,
        Style::Ridgeline,
    ];

    pub fn from_index(value: i64) -> Style {
        match value {
            1 => Style::Mirrored,
            2 => Style::Segmented,
            3 => Style::Caps,
            4 => Style::Line,
            5 => Style::Dots,
            6 => Style::Radial,
            7 => Style::Waterfall,
            8 => Style::Ridgeline,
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
            Style::Radial => 6,
            Style::Waterfall => 7,
            Style::Ridgeline => 8,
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
            Style::Radial => "SpectrumStyleRadial",
            Style::Waterfall => "SpectrumStyleWaterfall",
            Style::Ridgeline => "SpectrumStyleRidgeline",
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
            Style::Radial => "Radial",
            Style::Waterfall => "Waterfall",
            Style::Ridgeline => "Ridgeline",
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
    /// How many frames the history styles keep.
    pub history: usize,
}

impl Default for Bars {
    fn default() -> Self {
        Self {
            low: Color::rgb(0.19, 0.62, 1.0),
            high: Color::rgb(1.0, 0.36, 0.62),
            background: Some(Color::rgba(0.03, 0.05, 0.09, 0.85)),
            sensitivity: 1.0,
            style: Style::Bars,
            history: 48,
        }
    }
}

/// The last frames of band levels, newest last.
///
/// Waterfall and Ridgeline draw time, so they need to remember it. The buffer is
/// owned by the caller (the OBS source, the demo) and pushed through the same
/// `draw` call as every other style, so a source never has to care which style is
/// selected.
#[derive(Debug, Default)]
pub struct History {
    rows: std::collections::VecDeque<Vec<f32>>,
}

impl History {
    pub fn new() -> Self {
        Self {
            rows: std::collections::VecDeque::new(),
        }
    }

    /// Record one frame, keeping at most `limit` of them.
    pub fn push(&mut self, levels: &[f32], limit: usize) {
        let limit = limit.clamp(2, 256);
        self.rows.push_back(levels.to_vec());
        while self.rows.len() > limit {
            self.rows.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn iter(&self) -> std::collections::vec_deque::Iter<'_, Vec<f32>> {
        self.rows.iter()
    }
}

/// Draw a frame onto an empty canvas, recording it first so the history styles can
/// use it.
pub fn draw(canvas: &mut Canvas, bands: &[f32], options: &Bars, history: &mut History) {
    let levels: Vec<f32> = bands
        .iter()
        .map(|level| (level * options.sensitivity).clamp(0.0, 1.0))
        .collect();
    history.push(&levels, options.history);

    let width = canvas.width as f32;
    let height = canvas.height as f32;
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    if let Some(background) = options.background {
        canvas.fill_rect(Rect::new(0.0, 0.0, width, height), background);
    }

    match options.style {
        Style::Radial => draw_radial(canvas, &levels, options),
        Style::Waterfall => draw_waterfall(canvas, history, options),
        Style::Ridgeline => draw_ridgeline(canvas, history, options),
        _ => draw_columns(canvas, &levels, options),
    }
}

/// Paint one frame with no history behind it.
///
/// The history styles still work, they simply have a single row to show; a
/// caller that wants the trail calls [`draw`] with its own [`History`].
pub fn draw_bars(canvas: &mut Canvas, bands: &[f32], options: &Bars) {
    let mut history = History::new();
    draw(canvas, bands, options, &mut history);
}

/// The styles with one column per band.
fn draw_columns(canvas: &mut Canvas, levels: &[f32], options: &Bars) {
    let width = canvas.width as f32;
    let height = canvas.height as f32;
    let count = levels.len().max(1);
    let slot = width / count as f32;
    let gap = (slot * 0.18).clamp(0.5, 4.0);
    let bar_width = (slot - gap).max(0.5);
    let colour_at = |index: usize| -> Color {
        Color::lerp(options.low, options.high, index as f32 / count as f32)
    };

    if options.style == Style::Line {
        draw_line(canvas, levels, slot, &colour_at);
        return;
    }

    for (index, &level) in levels.iter().enumerate() {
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
                // Blocks in fixed places with a dark line between them, lit from
                // the bottom up, the way a hardware meter reads. Wide bars get flat
                // blocks that keep the steps visible. Whole pixels, or narrow lines
                // would be there in some places and not in others.
                let block = (bar_width * 0.75).min(height / 12.0).max(3.0).round();
                let pitch = block + (block * 0.35).max(1.0).round();
                let places = ((height + pitch - block) / pitch).floor().max(1.0);
                for place in 0..(level * places).ceil() as usize {
                    let y = height - block - place as f32 * pitch;
                    canvas.fill_rect(Rect::new(x, y, bar_width, block), colour);
                }
            }
            Style::Caps => {
                canvas.fill_rect(Rect::new(x, top, bar_width, column_height), colour);
                // A cap wider than the bar reads as a peak marker even at a
                // distance, where a one-pixel line would disappear.
                let inset = (bar_width * 0.15).min(2.0);
                let cap = Color::lerp(colour, Color::rgb(1.0, 1.0, 1.0), 0.55);
                canvas.fill_rect(
                    Rect::new(
                        x - inset,
                        (top - 2.0).max(0.0),
                        bar_width + inset * 2.0,
                        3.0,
                    ),
                    cap,
                );
            }
            Style::Dots => {
                // All of the dot stays in the frame, from silence to full level.
                let size = (bar_width * 0.7).clamp(3.0, 14.0);
                let cx = x + (bar_width - size) * 0.5;
                let cy = (height - size) * (1.0 - level);
                // Two crossed rects make a diamond, which reads as a dot.
                canvas.fill_rect(Rect::new(cx + size * 0.25, cy, size * 0.5, size), colour);
                canvas.fill_rect(Rect::new(cx, cy + size * 0.25, size, size * 0.5), colour);
            }
            Style::Line | Style::Radial | Style::Waterfall | Style::Ridgeline => {
                unreachable!("handled before this loop")
            }
        }
    }
}

/// Spokes around a circle: the first band points up, the rest follow clockwise.
fn draw_radial(canvas: &mut Canvas, levels: &[f32], options: &Bars) {
    let width = canvas.width as f32;
    let height = canvas.height as f32;
    let centre = (width * 0.5, height * 0.5);
    let outer = (width.min(height) * 0.5 - 2.0).max(4.0);
    let inner = (outer * 0.22).max(2.0);
    let count = levels.len().max(1);

    for (index, &level) in levels.iter().enumerate() {
        if level <= 0.001 {
            continue;
        }
        let colour = Color::lerp(options.low, options.high, index as f32 / count as f32);
        let angle =
            index as f32 / count as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let (sin, cos) = angle.sin_cos();
        let length = inner + (outer - inner) * level;
        // Two-pixel steps along the radius; the canvas has no line primitive.
        let mut r = inner;
        while r < length {
            let x = centre.0 + cos * r - 1.0;
            let y = centre.1 + sin * r - 1.0;
            canvas.fill_rect(Rect::new(x, y, 2.0, 2.0), colour);
            r += 2.0;
        }
        // A dot at the tip, so short spokes still read as spokes.
        let x = centre.0 + cos * length - 1.5;
        let y = centre.1 + sin * length - 1.5;
        canvas.fill_rect(Rect::new(x, y, 3.0, 3.0), colour);
    }
}

/// Time downwards, frequency across: one row per recorded frame.
fn draw_waterfall(canvas: &mut Canvas, history: &History, options: &Bars) {
    let width = canvas.width as f32;
    let height = canvas.height as f32;
    let rows = history.len().max(1);
    let row_height = height / rows as f32;
    let bands = history.iter().next().map(Vec::len).unwrap_or(0).max(1);
    let slot = width / bands as f32;

    for (age, levels) in history.iter().rev().enumerate() {
        // Newest at the bottom, like a sonogram running downwards.
        let y = height - row_height * (age as f32 + 1.0);
        for (index, &level) in levels.iter().enumerate() {
            if level <= 0.05 {
                continue;
            }
            // A gentle gamma keeps quiet frames dark instead of washing the
            // whole panel in colour.
            let shade = level.powf(1.6);
            let colour = Color::lerp(options.low, options.high, index as f32 / bands as f32)
                .with_alpha(0.12 + 0.88 * shade);
            canvas.fill_rect(
                Rect::new(index as f32 * slot, y, slot + 0.5, row_height + 0.5),
                colour,
            );
        }
    }
}

/// Offset ridges, the joy-plot look: each past frame sits behind and above.
fn draw_ridgeline(canvas: &mut Canvas, history: &History, options: &Bars) {
    let width = canvas.width as f32;
    let height = canvas.height as f32;
    let rows = history.len().max(1);
    let bands = history.iter().next().map(Vec::len).unwrap_or(0).max(1);
    let slot = width / bands as f32;
    let step = height * 0.55 / rows as f32;

    // Oldest first, so the newest ridge is drawn over its history.
    for (row, levels) in history.iter().enumerate() {
        let age = rows - 1 - row;
        let fade = 0.15 + 0.85 * (1.0 - age as f32 / rows as f32);
        let base = height - 2.0 - age as f32 * step;
        for (index, &level) in levels.iter().enumerate() {
            if level <= 0.01 {
                continue;
            }
            let colour = Color::lerp(options.low, options.high, index as f32 / bands as f32)
                .with_alpha(fade);
            let top = base - level * height * 0.4;
            canvas.fill_rect(Rect::new(index as f32 * slot, top, slot + 0.5, 2.0), colour);
        }
    }
}

/// A two-pixel line through the band tops, with a faint fill beneath it.
fn draw_line(canvas: &mut Canvas, levels: &[f32], slot: f32, colour_at: &dyn Fn(usize) -> Color) {
    let width = canvas.width as f32;
    let height = canvas.height as f32;
    if levels.is_empty() {
        return;
    }

    // Shade the area under the curve first, so the line sits on top.
    for (index, &level) in levels.iter().enumerate() {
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
        let index = (position as usize).min(levels.len() - 1);
        let fraction = (position - index as f32).clamp(0.0, 1.0);
        let current = levels[index];
        let next = levels.get(index + 1).copied().unwrap_or(current);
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
        let options = Bars {
            background: None,
            style,
            ..Bars::default()
        };
        // Fill the history first, so the time-based styles have a trail to draw
        // rather than one row.
        let mut history = History::new();
        for _ in 0..options.history {
            history.push(bands, options.history);
        }
        draw(&mut canvas, bands, &options, &mut history);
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
    fn the_panel_is_as_strong_as_it_was_asked_to_be() {
        for style in Style::ALL {
            let mut canvas = Canvas::new(100, 100);
            let options = Bars {
                background: Some(Color::rgba(0.0, 0.0, 0.0, 0.5)),
                style,
                ..Bars::default()
            };
            draw_bars(&mut canvas, &[0.0; 10], &options);
            let alpha = canvas.pixels[3];
            assert!((127..=128).contains(&alpha), "{style:?}: {alpha}");
        }
    }

    /// The rows that the first of the bands paints, from the top.
    fn rows_of_the_first_band(canvas: &Canvas) -> Vec<usize> {
        let width = canvas.width as usize;
        let rows = 0..canvas.height as usize;
        rows.filter(|y| (0..width / 2).any(|x| canvas.pixels[(y * width + x) * 4 + 3] > 0))
            .collect()
    }

    #[test]
    fn a_dot_sits_at_the_level_of_its_band() {
        // Bars of 20 px, so dots of 14 px that travel 86 of the 100 px.
        for (level, top) in [
            (1.0, 0.0),
            (0.75, 21.5),
            (0.5, 43.0),
            (0.25, 64.5),
            (0.01, 85.1),
        ] {
            let canvas = painted(Style::Dots, &[level, 0.0], 48, 100);
            let rows = rows_of_the_first_band(&canvas);
            let first = *rows.first().expect("a dot");
            assert!(
                (first as f32 - top).abs() <= 1.0,
                "level {level} at {first}"
            );
            assert!((14..=15).contains(&rows.len()), "{} rows", rows.len());
        }
    }

    #[test]
    fn blocks_stay_in_place_and_grow_in_number() {
        for (width, height) in [(48, 100), (48, 320), (600, 100)] {
            let mut lit: Vec<usize> = Vec::new();
            let mut steps = 0;
            for level in 1..=100 {
                let bands = [level as f32 / 100.0, 0.0];
                let canvas = painted(Style::Segmented, &bands, width, height);
                let rows = rows_of_the_first_band(&canvas);
                assert!(
                    lit.iter().all(|row| rows.contains(row)),
                    "{width}x{height}: a block moved or went out at {level} %"
                );
                steps += usize::from(rows.len() > lit.len());
                lit = rows;
            }
            assert!(steps >= 8, "{width}x{height}: only {steps} blocks");
            assert!(
                lit.contains(&(height as usize - 1)),
                "it starts at the bottom"
            );
            let room = lit[0] as f32 / height as f32;
            assert!(room < 0.12, "{width}x{height}: full level leaves {room}");
        }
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
        // Alternating loud and silent bands, so every style has gaps to leave.
        let bands = [0.9, 0.0, 0.7, 0.0, 0.8, 0.0, 0.6, 0.0];
        for style in Style::ALL {
            let canvas = painted(style, &bands, 200, 100);
            let covered = covered_pixels(&canvas);
            assert!(covered > 200, "{style:?} painted almost nothing");
            assert!(covered < 200 * 100, "{style:?} painted the whole frame");
        }
    }

    /// Where the rows or columns of a picture are painted: from, and up to.
    fn runs(painted: impl Iterator<Item = bool>) -> Vec<(usize, usize)> {
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for (at, _) in painted.enumerate().filter(|(_, painted)| *painted) {
            match runs.last_mut() {
                Some(last) if last.1 == at => last.1 += 1,
                _ => runs.push((at, at + 1)),
            }
        }
        runs
    }

    #[test]
    fn segmented_leaves_dark_lines_of_one_width() {
        // Bars of 20, 4.92 and 2.46 px: blocks of a twelfth of the height, of three
        // quarters of the bar, and of the least there is.
        for (width, bands, block, line, places) in
            [(48, 2, 8, 3, 9), (600, 100, 4, 1, 20), (600, 200, 3, 1, 25)]
        {
            let rows = |level: f32| {
                let canvas = painted(Style::Segmented, &vec![level; bands], width, 100);
                let alpha = |y: usize| canvas.pixels[y * width as usize * 4 + 3];
                runs((0..100).map(|y| alpha(y) > 0))
            };
            for place in 1..=places {
                let lit = rows((place as f32 - 0.01) / places as f32);
                let wanted: Vec<(usize, usize)> = (0..place)
                    .rev()
                    .map(|below| 100 - below * (block + line))
                    .map(|bottom| (bottom - block, bottom))
                    .collect();
                assert_eq!(lit, wanted, "{place} of {places} blocks, {bands} bands");
            }
            assert_eq!(rows(1.0).len(), places, "{bands} bands");
        }
    }

    #[test]
    fn a_cap_is_wider_than_its_bar_and_sits_on_it() {
        // Bars of 20 px that start at 0 and at 24.
        let columns = |level: f32, y: usize| {
            let canvas = painted(Style::Caps, &[0.0, level], 48, 100);
            runs((0..48).map(|x| canvas.pixels[(y * 48 + x) * 4 + 3] > 0))
        };
        for (level, cap) in [(0.5, 48), (1.0, 0)] {
            for y in 0..100 {
                let wanted = match y {
                    _ if y < cap => vec![],
                    _ if y < cap + 3 => vec![(22, 46)],
                    _ => vec![(24, 44)],
                };
                assert_eq!(columns(level, y), wanted, "row {y} at {level}");
            }
        }
    }

    #[test]
    fn no_bands_are_no_picture() {
        for style in Style::ALL {
            assert_eq!(covered_pixels(&painted(style, &[], 60, 40)), 0, "{style:?}");
        }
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
    fn a_waterfall_puts_the_newest_frame_at_the_bottom() {
        let mut canvas = Canvas::new(80, 40);
        let options = Bars {
            background: None,
            style: Style::Waterfall,
            history: 4,
            ..Bars::default()
        };
        let mut history = History::new();
        history.push(&[1.0], options.history); // an old loud frame
        history.push(&[0.0], options.history); // the newest frame is silent
        draw(&mut canvas, &[0.0], &options, &mut history);

        let row = |y: usize| {
            (0..80)
                .filter(|&x| canvas.pixels[(y * 80 + x) * 4 + 3] > 0)
                .count()
        };
        assert_eq!(row(38), 0, "the newest row is silent");
        assert!(row(4) > 0, "the oldest row still shows its level");
    }

    #[test]
    fn radial_spokes_reach_outwards_from_the_centre() {
        let bands = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let canvas = painted(Style::Radial, &bands, 80, 80);
        let painted_at = |x: usize, y: usize| canvas.pixels[(y * 80 + x) * 4 + 3] > 0;

        // The first band points up, so the top centre is painted and the
        // opposite side stays empty.
        assert!(
            (36..45).any(|x| painted_at(x, 3)),
            "the spoke reaches the top"
        );
        assert!(
            !(0..80).any(|x| painted_at(x, 76)),
            "the bottom stays clear"
        );
    }

    #[test]
    fn a_ridgeline_stacks_past_frames() {
        let bands = [0.8, 0.5, 0.2, 0.1, 0.0, 0.0, 0.0, 0.0];
        let one_row = {
            let mut canvas = Canvas::new(160, 80);
            let options = Bars {
                background: None,
                style: Style::Ridgeline,
                ..Bars::default()
            };
            let mut history = History::new();
            history.push(&bands, 1);
            draw(&mut canvas, &bands, &options, &mut history);
            covered_pixels(&canvas)
        };
        let many_rows = painted(Style::Ridgeline, &bands, 160, 80);
        assert!(
            covered_pixels(&many_rows) > one_row * 2,
            "a filled history draws more ridges than a single frame"
        );
    }

    #[test]
    fn a_ridgeline_puts_the_newest_frame_in_front() {
        let mut canvas = Canvas::new(80, 100);
        let options = Bars {
            background: None,
            style: Style::Ridgeline,
            ..Bars::default()
        };
        // Old frames are loud on the left, the newest one only on the right.
        let mut history = History::new();
        for _ in 0..3 {
            history.push(&[1.0, 0.0], options.history);
        }
        draw(&mut canvas, &[0.0, 1.0], &options, &mut history);

        let ridges = |x: usize| -> Vec<(usize, u8)> {
            (0..100)
                .map(|y| (y, canvas.pixels[(y * 80 + x) * 4 + 3]))
                .filter(|(_, alpha)| *alpha > 0)
                .collect()
        };
        let (old, new) = (ridges(20), ridges(60));
        let lowest_old = old.last().expect("the trail is drawn").0;
        assert!(new[0].0 > lowest_old, "the newest ridge is the front one");
        assert!(new.iter().any(|(_, alpha)| *alpha == 255), "and not faded");
        assert!(old.iter().all(|(_, alpha)| *alpha < 255), "the trail is");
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
