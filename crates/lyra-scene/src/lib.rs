//! Turns a lyric timeline plus a clock reading into a backend-neutral scene.
//!
//! The output is a flat command list. A backend either rasterises it directly
//! (D3D11, `gs_*`, a software recorder) or digests it into a golden file. Keeping
//! the geometry out of the backend is what lets one renderer serve a standalone
//! overlay, an OBS source and an offscreen test at the same time.

#![forbid(unsafe_code)]

use lyra_model::{Cursor, Line, Lyrics, Role};

/// Axis-aligned rectangle in pixels, origin at the top left.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

/// Linear RGBA colour, all components in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    pub const WHITE: Color = Color::rgb(1.0, 1.0, 1.0);
    pub const TRANSPARENT: Color = Color::rgba(0.0, 0.0, 0.0, 0.0);

    pub fn with_alpha(mut self, a: f32) -> Self {
        self.a = a;
        self
    }

    pub fn lerp(a: Color, b: Color, t: f32) -> Color {
        // Snap at the ends: interpolating in f32 would return 0.24000001 instead
        // of the exact endpoint colour, which breaks equality checks and makes
        // fully sung glyphs differ from the theme colour by one ulp.
        if t <= 0.0 {
            return a;
        }
        if t >= 1.0 {
            return b;
        }
        Color {
            r: a.r + (b.r - a.r) * t,
            g: a.g + (b.g - a.g) * t,
            b: a.b + (b.b - a.b) * t,
            a: a.a + (b.a - a.a) * t,
        }
    }
}

/// Horizontal alignment of a text block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    Left,
    #[default]
    Center,
    Right,
}

/// The direction lyrics flow in the frame.
///
/// Horizontal writing is the default: each line reads left to right and the
/// following lines are stacked below. Vertical writing reads each line from top
/// to bottom, puts the following lines in columns to the left of the active one,
/// and turns CJK punctuation the way Japanese and Chinese typesetting expects.
///
/// Vertical writing is used only for a Japanese or Chinese document, or a mix
/// of the two: its displayed text must contain at least one Han or kana
/// character and consist solely of Han, kana, CJK punctuation, digits and
/// whitespace. A document with Latin letters, Hangul or any other script stays
/// horizontal as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WritingMode {
    #[default]
    Horizontal,
    Vertical,
}

/// Optional settings for a centred block of CJK columns. These apply only
/// after the document has passed the vertical writing eligibility check.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VerticalLayout {
    pub margin_pct: Option<f32>,
    pub lines_ahead: Option<usize>,
    pub frame_px: Option<(f32, f32)>,
    pub fit_flights: bool,
}

/// Which box a decoration is positioned against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaceBox {
    /// The whole canvas.
    #[default]
    Frame,
    /// The rounded panel, which currently covers the frame.
    Panel,
    /// The active line's text box.
    Line,
    /// The text block, active line plus the lines after it.
    Block,
}

/// A straight flight that fades in and out, scheduled on the song clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flight {
    pub travel_px: (f32, f32),
    pub delay_ms: u32,
    pub duration_ms: u32,
    pub period_ms: u32,
}

/// Normalised mix levels supplied once per video frame. A host without
/// audio uses the default, which leaves timed motion running on its own.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioLevels {
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub beat: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AudioBand {
    Bass,
    Mid,
    Treble,
    Beat,
}

/// Parameters shared by the periodic and audio-driven parts of a motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub pivot: (f32, f32),
    pub spin_rpm: f32,
    pub swing_deg: f32,
    pub float_px: f32,
    pub pulse: f32,
    pub period_ms: u32,
    pub band: Option<AudioBand>,
    pub audio_scale: f32,
    pub audio_brightness: f32,
}

/// The pose of one sprite for a single frame. The rasteriser consumes it
/// directly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpritePose {
    pub pivot: (f32, f32),
    pub radians: f32,
    pub scale: f32,
    pub brightness: f32,
}

impl Motion {
    fn sample(self, ms: i64, audio: AudioLevels) -> (f32, SpritePose) {
        let period = i64::from(self.period_ms.max(1));
        let wave = (std::f32::consts::TAU * ms.rem_euclid(period) as f32 / period as f32).sin();
        let turns = (ms as f64 * f64::from(self.spin_rpm) / 60000.0).fract();
        let level = match self.band {
            Some(AudioBand::Bass) => audio.bass,
            Some(AudioBand::Mid) => audio.mid,
            Some(AudioBand::Treble) => audio.treble,
            Some(AudioBand::Beat) => audio.beat,
            None => 0.0,
        }
        .clamp(0.0, 1.0);
        let pose = SpritePose {
            pivot: self.pivot,
            radians: turns as f32 * std::f32::consts::TAU + self.swing_deg.to_radians() * wave,
            scale: (1.0 + self.pulse * wave + level * self.audio_scale).clamp(0.1, 3.0),
            brightness: (1.0 + level * self.audio_brightness).clamp(0.0, 3.0),
        };
        (self.float_px * wave, pose)
    }
}

/// A sprite placed against a layout box.
///
/// `at` is a fraction of the box: `(0.0, 0.0)` is its top-left and `(1.0, 1.0)`
/// its bottom-right, so `PlaceBox::Panel` with `(0.0, 0.0)` is the panel's
/// top-left corner whatever the frame size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decoration {
    /// Index into the backend's sprite table.
    pub image: usize,
    pub place: PlaceBox,
    pub at: (f32, f32),
    pub offset_px: (f32, f32),
    pub size_px: (f32, f32),
    /// Drawn under or over the text.
    pub over_text: bool,
    pub opacity: f32,
    pub flight: Option<Flight>,
    pub motion: Option<Motion>,
}

impl Default for Decoration {
    fn default() -> Self {
        Self {
            image: 0,
            place: PlaceBox::Frame,
            at: (0.0, 0.0),
            offset_px: (0.0, 0.0),
            size_px: (64.0, 64.0),
            over_text: true,
            opacity: 1.0,
            flight: None,
            motion: None,
        }
    }
}

/// One line styled differently from the rest.
///
/// Presenters use this to colour a chorus, or to make one line larger; a style
/// that says nothing leaves the line on the theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineStyle {
    /// Zero-based line index in the document.
    pub line: usize,
    pub sung: Option<Color>,
    pub unsung: Option<Color>,
    pub font_px: Option<f32>,
}

/// How a line arrives.
///
/// The line appears at `line.start_ms`, so a transition is a fade of its first
/// `fade_ms`, optionally sliding up `slide_px` into place. Nothing happens to the
/// timeline: the line is never late, only faint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    pub fade_ms: u32,
    pub slide_px: f32,
    /// Fade the line out over this long after it ends; zero keeps it on screen
    /// at full strength until the next one replaces it.
    pub out_ms: u32,
}

impl Default for Transition {
    fn default() -> Self {
        Self {
            fade_ms: 220,
            slide_px: 12.0,
            out_ms: 0,
        }
    }
}

/// A burst of sprite particles from a line.
///
/// Nothing is simulated: a particle's position is a closed form of its age, so
/// the same frame time always produces the same picture and a dropped frame
/// costs nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Emit {
    /// Slot in the backend's sprite table.
    pub image: usize,
    pub count: usize,
    pub lifetime_ms: (u32, u32),
    /// Pixels per second, `(min, max)` for each axis.
    pub velocity_px_s: ((f32, f32), (f32, f32)),
    pub gravity_px_s2: f32,
    pub size_px: (f32, f32),
    pub opacity: f32,
}

impl Default for Emit {
    fn default() -> Self {
        Self {
            image: 0,
            count: 24,
            lifetime_ms: (600, 1_400),
            velocity_px_s: ((-40.0, 40.0), (-140.0, -40.0)),
            gravity_px_s2: 60.0,
            size_px: (3.0, 9.0),
            opacity: 0.85,
        }
    }
}

/// The three dots that fill an instrumental gap.
///
/// A gap with nothing in it reads as a broken overlay; a small pulse reads as a
/// player waiting for the next line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Interlude {
    pub dots: usize,
    /// One full pulse, in milliseconds.
    pub period_ms: u32,
}

impl Default for Interlude {
    fn default() -> Self {
        Self {
            dots: 3,
            period_ms: 900,
        }
    }
}

/// The current character grows while its neighbours shrink, and the emphasis
/// travels through the line as it is sung.
///
/// The recording this comes from gives the focused glyph about twice the height
/// and fades its neighbours to roughly a third, which is what makes the line
/// read as being drawn rather than typeset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Emphasis {
    pub scale: f32,
    pub neighbour_scale: f32,
    pub neighbour_opacity: f32,
}

impl Default for Emphasis {
    fn default() -> Self {
        Self {
            scale: 2.0,
            neighbour_scale: 0.55,
            neighbour_opacity: 0.35,
        }
    }
}

/// A two-stop colour ramp across a line of text.
///
/// The stops are absolute canvas positions along the flow axis rather than
/// per-glyph ones, so every glyph of a line samples the same ramp and the
/// colour runs continuously through the words. For horizontal glyphs `x0` and
/// `x1` are canvas x positions; for vertical glyphs they are canvas y
/// positions, from the top of the column to its bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gradient {
    pub from: Color,
    pub to: Color,
    /// First stop along the flow axis (canvas x, or canvas y when vertical).
    pub x0: f32,
    /// Last stop along the flow axis (canvas x, or canvas y when vertical).
    pub x1: f32,
}

impl Gradient {
    /// The colour at a position along the flow axis, clamped to the ramp's ends.
    pub fn at(&self, position: f32) -> Color {
        let span = (self.x1 - self.x0).max(1.0);
        let t = ((position - self.x0) / span).clamp(0.0, 1.0);
        Color::lerp(self.from, self.to, t)
    }
}

/// Stroke around the glyphs, drawn behind the fill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outline {
    /// How far the stroke reaches beyond the glyph edge of the lyric line; smaller
    /// text gets a stroke that is thinner in proportion.
    pub px: f32,
    pub color: Color,
}

impl Default for Outline {
    fn default() -> Self {
        Self {
            px: 2.0,
            color: Color::rgb(1.0, 1.0, 1.0),
        }
    }
}

/// Drop shadow for the text pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub dx: f32,
    pub dy: f32,
    pub blur_px: f32,
    pub color: Color,
}

impl Default for Shadow {
    fn default() -> Self {
        Self {
            dx: 0.0,
            dy: 2.0,
            blur_px: 2.0,
            color: Color::rgba(0.0, 0.0, 0.0, 0.33),
        }
    }
}

/// The karaoke boundary inside a glyph.
///
/// `x` is canvas space along the flow axis, so one value serves every glyph on
/// the line: it is an x coordinate for horizontal glyphs and a y coordinate
/// for vertical ones. The renderer blends from the glyph colour to `sung`
/// across `feather` pixels, which is what turns a stepped highlight into a
/// sweep.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wipe {
    /// Boundary along the flow axis (canvas x, or canvas y when vertical).
    pub x: f32,
    pub feather: f32,
    pub sung: Color,
}

/// Everything the scene builder needs to know about appearance.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub font_px: f32,
    pub line_gap_px: f32,
    pub sung: Color,
    pub unsung: Color,
    pub idle: Color,
    pub translation: Color,
    /// Translation line under the lyric; zero hides it.
    pub translation_px: f32,
    /// Alpha multiplier for the translation line.
    pub translation_opacity: f32,
    /// Romanisation line under the translation; zero hides it.
    pub romanization_px: f32,
    pub romanization_opacity: f32,
    pub shadow: Option<Shadow>,
    /// Stroke drawn behind the fill; `None` keeps the flat look.
    pub outline: Option<Outline>,
    /// Sprite decorations, positioned against the frame, panel or text boxes.
    pub decorations: Vec<Decoration>,
    /// The frame the decorations were sized for. In a smaller one they shrink with
    /// it, offsets included; in a larger one they keep their size.
    pub decorations_frame_px: Option<(f32, f32)>,
    /// Two-stop ramp applied to every line's fill, along its flow axis.
    pub gradient: Option<(Color, Color)>,
    /// Travelling emphasis on the active line.
    pub emphasis: Option<Emphasis>,
    /// Dots drawn in a gap between lines.
    pub interlude: Option<Interlude>,
    /// Sprite particles emitted when a line starts.
    pub emit: Option<Emit>,
    /// Lines that differ from the rest.
    pub line_styles: Vec<LineStyle>,
    /// How a line arrives (see [`Transition`]).
    pub transition: Option<Transition>,
    pub align: Align,
    /// Direction the lyrics flow in. Horizontal unless a style or host asks
    /// for vertical writing.
    pub writing_mode: WritingMode,
    pub vertical: Option<VerticalLayout>,
    pub margin_px: f32,
    /// How many upcoming lines to show under the active one.
    pub lines_ahead: usize,
    /// Position of the active line along the flow axis, as a fraction of the
    /// frame. In horizontal writing this is its top, down the height; in
    /// vertical writing it is its right edge, across the width.
    ///
    /// Ignored when `center_vertically` is set.
    pub anchor: f32,
    /// Shift the drawn text so its block sits in the middle of the frame.
    ///
    /// A strip anchored by `anchor` grows downwards from that point, so the
    /// visible text sits below the middle whenever anything follows the active
    /// line. A backend that owns its own rectangle - the OBS source - wants the
    /// block centred instead.
    pub center_vertically: bool,
    /// Optional panel behind the lyrics. `None` keeps the overlay transparent.
    pub backdrop: Option<Color>,
    /// Corner radius of the backdrop panel, in pixels. Zero keeps the square
    /// rectangle the overlay shipped with.
    pub panel_radius: f32,
    /// Border drawn around the panel, plus its width in pixels.
    pub panel_border: Option<Color>,
    pub panel_border_px: f32,
    /// Draw the current album art behind the lyrics when the backend has it.
    pub artwork: bool,
    /// Blur radius for the artwork backdrop, in canvas pixels.
    pub artwork_blur: f32,
    /// Halo strength around the sung text, `0.0` for none.
    pub glow: f32,
    pub beat_glow: f32,
    /// Width of the wipe blend band, as a fraction of the font size.
    pub wipe_feather: f32,
    /// Darkening applied to the artwork, `0.0..=1.0`.
    pub artwork_scrim: f32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            font_px: 56.0,
            line_gap_px: 18.0,
            sung: Color::rgb(1.0, 0.84, 0.24),
            unsung: Color::rgb(0.92, 0.93, 0.96),
            idle: Color::rgba(0.72, 0.75, 0.82, 0.55),
            translation: Color::rgba(0.85, 0.87, 0.92, 0.85),
            translation_px: 32.0,
            translation_opacity: 1.0,
            romanization_px: 24.0,
            romanization_opacity: 0.6,
            shadow: Some(Shadow::default()),
            outline: None,
            decorations: Vec::new(),
            decorations_frame_px: None,
            gradient: None,
            emphasis: None,
            interlude: None,
            emit: None,
            transition: None,
            line_styles: Vec::new(),
            align: Align::Center,
            writing_mode: WritingMode::Horizontal,
            vertical: None,
            margin_px: 80.0,
            lines_ahead: 1,
            anchor: 0.62,
            center_vertically: false,
            backdrop: None,
            panel_radius: 0.0,
            panel_border: None,
            panel_border_px: 0.0,
            artwork: true,
            artwork_blur: 32.0,
            artwork_scrim: 0.6,
            wipe_feather: 0.35,
            glow: 0.0,
            beat_glow: 0.0,
        }
    }
}

impl Theme {
    /// The default look with its text at `font_px`, and the translation and the
    /// romanisation in proportion to it.
    pub fn sized(font_px: f32) -> Self {
        let mut theme = Self::default();
        theme.resize_text(font_px);
        theme
    }

    /// Give the text another size and keep what was sized to go with it in
    /// proportion: the translation, the romanisation and lines with a size of
    /// their own.
    ///
    /// This is for a host that has a text size of its own. Only changing `font_px`
    /// would put a large line over a tiny translation, or a small one over a
    /// larger translation, and leave the line a package made larger smaller than
    /// the rest.
    pub fn resize_text(&mut self, font_px: f32) {
        let ratio = font_px / self.font_px;
        self.font_px = font_px;
        if !ratio.is_finite() {
            return;
        }
        self.translation_px *= ratio;
        self.romanization_px *= ratio;
        for style in &mut self.line_styles {
            style.font_px = style.font_px.map(|px| px * ratio);
        }
    }
}

/// Font metrics, abstracted so layout can be tested without a font stack.
pub trait TextMetrics {
    /// Horizontal advance of one character, in pixels.
    fn advance_px(&self, ch: char, size_px: f32) -> f32;
    /// Height of one line box, in pixels.
    fn line_height_px(&self, size_px: f32) -> f32;
}

/// Rough monospace-ish metrics: wide glyphs for CJK, narrower for Latin.
///
/// Used by tests and by the CLI preview. The real renderer supplies metrics
/// derived from the shaped glyph run.
#[derive(Debug, Clone, Copy)]
pub struct ApproxMetrics {
    pub latin_ratio: f32,
    pub line_ratio: f32,
}

impl Default for ApproxMetrics {
    fn default() -> Self {
        Self {
            latin_ratio: 0.55,
            line_ratio: 1.35,
        }
    }
}

impl TextMetrics for ApproxMetrics {
    fn advance_px(&self, ch: char, size_px: f32) -> f32 {
        let w = if is_wide(ch) {
            size_px
        } else {
            size_px * self.latin_ratio
        };
        w.max(1.0)
    }

    fn line_height_px(&self, size_px: f32) -> f32 {
        size_px * self.line_ratio
    }
}

/// A stable pseudo-random integer per particle index: the burst must look the
/// same on every frame, so nothing here may depend on time or address.
fn hash_index(index: usize) -> u32 {
    let mut x = index as u32 ^ 0x9E37_79B9;
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    x = x.wrapping_mul(0xC2B2_AE35);
    x ^ (x >> 16)
}

fn hash_unit(seed: u32, slot: u32) -> f32 {
    let mixed = hash_index(seed as usize + slot as usize * 7919);
    (mixed & 0xFFFF) as f32 / 65_535.0
}

fn lerp_f32(min: f32, max: f32, t: f32) -> f32 {
    min + (max - min) * t.clamp(0.0, 1.0)
}

fn lerp_u32(range: (u32, u32), seed: u32) -> u32 {
    let (min, max) = (range.0.min(range.1), range.0.max(range.1));
    min + ((max - min) as f32 * hash_unit(seed, 4)) as u32
}

/// Where the middle of the wipe's band is when `sung` of `total` pixels are sung.
///
/// The band is centred on the boundary, so half of it would cover the first
/// letters before a line starts and the last ones after it has ended. Near both
/// ends the boundary runs ahead far enough to clear the text.
fn wipe_offset(sung: f32, total: f32, feather: f32) -> f32 {
    let reach = feather * 0.5;
    let zone = reach.min(total * 0.5);
    if zone <= 0.0 {
        return sung;
    }
    let left = total - sung;
    if sung < zone {
        sung - reach * (1.0 - sung / zone)
    } else if left < zone {
        sung + reach * (1.0 - left / zone)
    } else {
        sung
    }
}

/// JLReq sets ruby at half the size of the text it annotates (§3.3.4).
fn ruby_px(font_px: f32) -> f32 {
    (font_px * 0.5).max(9.0)
}

/// East-Asian wide and fullwidth ranges, plus emoji blocks.
pub fn is_wide(ch: char) -> bool {
    matches!(ch as u32,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1FAFF
    )
}

/// Which pass a command belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Backdrop,
    Shadow,
    Text,
    Translation,
    Chrome,
}

/// How a glyph is oriented and which way its wipe and gradient travel.
///
/// [`Self::Horizontal`] is the ordinary inline glyph. [`Self::Vertical`] is an
/// upright glyph in a vertical column: its wipe and colour ramp run top to
/// bottom. [`Self::VerticalRotated`] is the same column glyph turned 90 degrees
/// clockwise, as vertical typesetting does for brackets, dashes and ellipses;
/// its wipe and ramp still run along the column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlyphOrientation {
    #[default]
    Horizontal,
    Vertical,
    VerticalRotated,
}

/// One drawable primitive.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// Album art backdrop. The backend owns the artwork; this command only says
    /// how to compose it, which keeps the scene free of image data.
    Backdrop {
        opacity: f32,
        blur: f32,
        scrim: f32,
    },
    Rect {
        rect: Rect,
        color: Color,
    },
    /// A sprite from the backend's table, drawn at `rect`.
    ///
    /// A side of zero length stands for the picture's own, which only the backend
    /// knows. The corner of `rect` then marks the point `at` of the picture, as a
    /// fraction of it.
    Sprite {
        rect: Rect,
        at: (f32, f32),
        image: usize,
        opacity: f32,
        pose: Option<SpritePose>,
    },
    /// A panel behind the text: a rounded rectangle, optionally with a border.
    /// A style package describes this; `radius` and `border_px` are in pixels.
    Panel {
        rect: Rect,
        radius: f32,
        fill: Color,
        border: Color,
        border_px: f32,
    },
    Glyph {
        rect: Rect,
        ch: char,
        color: Color,
        layer: Layer,
        size_px: f32,
        wipe: Option<Wipe>,
        /// Dilate the glyph by this many pixels before blitting: the stroke
        /// pass. Zero draws the glyph as is.
        stroke_px: f32,
        /// Colour ramp over the line, sampled per pixel by the backend.
        gradient: Option<Gradient>,
        /// Orientation of the glyph, and the axis its wipe and ramp use.
        orientation: GlyphOrientation,
    },
}

/// A frame worth of commands.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub width: u32,
    pub height: u32,
    pub time_ms: i64,
    pub line_index: Option<usize>,
    pub cmds: Vec<Cmd>,
}

/// Move drawn commands down the frame.
fn shift_down(cmds: &mut [Cmd], offset: f32) {
    for cmd in cmds {
        match cmd {
            Cmd::Rect { rect, .. }
            | Cmd::Panel { rect, .. }
            | Cmd::Sprite { rect, .. }
            | Cmd::Glyph { rect, .. } => rect.y += offset,
            Cmd::Backdrop { .. } => {}
        }
    }
}

/// Move drawn commands across the frame.
fn shift_across(cmds: &mut [Cmd], offset: f32) {
    for cmd in cmds {
        match cmd {
            Cmd::Rect { rect, .. }
            | Cmd::Panel { rect, .. }
            | Cmd::Sprite { rect, .. }
            | Cmd::Glyph { rect, .. } => rect.x += offset,
            Cmd::Backdrop { .. } => {}
        }
    }
}

/// How a glyph is set inside a vertical column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VerticalForm {
    /// Centred in its em cell, as Han, kana and digits are.
    Upright,
    /// An ideographic comma or full stop, moved from the lower-left of the
    /// horizontal glyph cell to the upper-right of the vertical one (JLReq).
    TopRight,
    /// Turned a quarter turn clockwise: brackets, dashes, the long vowel mark
    /// and ellipses. UAX #50 calls this Rotated or Transformed-Rotated.
    Rotated,
}

/// Whether `ch` is one of the characters vertical CJK typography can set.
fn is_vertical_char(ch: char) -> bool {
    if ch.is_ascii_digit() || ch.is_whitespace() {
        return true;
    }
    matches!(
        ch as u32,
        // Han: unified ideographs, compatibility ideographs and the extensions.
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x323AF
            // Hiragana, katakana and the kana extensions.
            | 0x3041..=0x309F
            | 0x30A0..=0x30FF
            | 0x31F0..=0x31FF
            | 0xFF66..=0xFF9F
            // CJK symbols and punctuation: ideographic space, 、。〃々〆〇,
            // brackets, the wave dash and the iteration marks.
            | 0x3000..=0x303F
            // Fullwidth punctuation and digits. Fullwidth Latin letters are
            // deliberately absent: they stay horizontal.
            | 0xFF01..=0xFF0F
            | 0xFF10..=0xFF19
            | 0xFF1A..=0xFF20
            | 0xFF3B..=0xFF40
            | 0xFF5B..=0xFF65
            | 0xFFE0..=0xFFE6
            // Dashes, quotation marks and ellipses used in vertical text.
            | 0x2010..=0x2015
            | 0x2018..=0x2027
            | 0x2212
            // CJK compatibility forms and the already-vertical forms.
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE4F
    )
}

/// Whether `ch` is a Han or kana letter that identifies Japanese or Chinese
/// text.
///
/// Punctuation, digits, whitespace and sound marks such as `ー` or `゛` do not
/// identify a language on their own. Without one of these letters, a document
/// has no Japanese or Chinese text to set vertically.
fn is_vertical_letter(ch: char) -> bool {
    matches!(
        ch as u32,
        // Han ideographs and their extensions, plus the ideographic iteration
        // and closing marks and the ideographic number zero.
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x323AF
            | 0x3005..=0x3007
            | 0x303B
            // Hiragana and katakana letters, including the iteration marks,
            // voiced iteration marks and the katakana phonetic extensions.
            | 0x3041..=0x3096
            | 0x309D..=0x309F
            | 0x30A1..=0x30FA
            | 0x30FD..=0x30FF
            | 0x31F0..=0x31FF
            // Halfwidth katakana letters. FF70 is the prolonged sound mark,
            // and FF9E..=FF9F are voicing marks, not letters.
            | 0xFF66..=0xFF6F
            | 0xFF71..=0xFF9D
    )
}

/// Whether `text` is Japanese or Chinese text that may appear in a vertical
/// CJK column.
///
/// Every character must be Han, kana, CJK punctuation, a digit or whitespace,
/// and at least one character must be a Han or kana letter. A string made only
/// of digits, punctuation or whitespace is not enough to choose vertical
/// writing, and any letter from another language keeps it horizontal.
pub fn supports_vertical_text(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_vertical_char) && text.chars().any(is_vertical_letter)
}

/// Whether the document can be set vertically as a whole when translations
/// and romanisations are shown.
///
/// Every displayed part counts: the lyric lines, translations, romanisations
/// and ruby readings. The document must be Japanese, Chinese or a mix of the
/// two, so at least one displayed part has to contain a Han or kana letter.
/// Digits, punctuation and whitespace are allowed inside such a document but
/// do not qualify on their own. One Latin letter, Hangul syllable, letter from
/// another language or unsupported symbol keeps the document horizontal, where
/// it reads normally.
pub fn supports_vertical_layout(lyrics: &Lyrics) -> bool {
    supports_vertical_layout_with(lyrics, true, true)
}

/// Whether the document can be set vertically with the given parts visible.
///
/// A translation or romanisation the style hides with a size of zero is not
/// drawn and therefore does not count against eligibility. Ruby readings are
/// always drawn.
fn supports_vertical_layout_with(
    lyrics: &Lyrics,
    translation_visible: bool,
    romanization_visible: bool,
) -> bool {
    let mut any_letter = false;
    let fits = |text: &str, any_letter: &mut bool| {
        if text.is_empty() {
            return true;
        }
        *any_letter |= text.chars().any(is_vertical_letter);
        text.chars().all(is_vertical_char)
    };
    for line in &lyrics.lines {
        if !fits(&line.text, &mut any_letter)
            || (translation_visible
                && !fits(line.translation.as_deref().unwrap_or(""), &mut any_letter))
            || (romanization_visible
                && !fits(line.romanization.as_deref().unwrap_or(""), &mut any_letter))
            || line
                .ruby
                .iter()
                .any(|ruby| !fits(&ruby.reading, &mut any_letter))
        {
            return false;
        }
    }
    any_letter
}

/// How one vertical character is drawn inside its cell.
fn vertical_form(ch: char) -> VerticalForm {
    match ch {
        // The commas and full stops of Japanese and Chinese vertical text sit
        // in the upper-right quadrant of the character square.
        '\u{3001}' | '\u{3002}' | '\u{FF0C}' | '\u{FF0E}' | '\u{FF61}' | '\u{FF64}' => {
            VerticalForm::TopRight
        }
        // UAX #50 Rotated or Transformed-Rotated, with rotation as fallback.
        '\u{2010}'..='\u{2015}'
        | '\u{2018}'..='\u{201F}'
        | '\u{2024}'..='\u{2027}'
        | '\u{2212}'
        | '\u{3008}'..='\u{3011}'
        | '\u{3014}'..='\u{301F}'
        | '\u{3030}'
        | '\u{30A0}'
        | '\u{30FC}'
        | '\u{FF08}'..='\u{FF09}'
        | '\u{FF0D}'
        | '\u{FF3B}'
        | '\u{FF3D}'
        | '\u{FF3F}'
        | '\u{FF5B}'
        | '\u{FF5C}'
        | '\u{FF5D}'
        | '\u{FF5E}'
        | '\u{FF5F}'..='\u{FF60}'
        | '\u{FF62}'..='\u{FF63}'
        | '\u{FF70}'
        | '\u{FFE3}' => VerticalForm::Rotated,
        _ => VerticalForm::Upright,
    }
}
// The layout of one line and of one plain run, grouped so the helpers take
// data instead of a long argument list.

/// Where one lyric line sits and how it is timed.
struct LineSlot<'a> {
    line: &'a Line,
    /// Zero-based index in the document, for per-line overrides.
    index: usize,
    top: f32,
    time_ms: i64,
    max_width: f32,
    karaoke: bool,
    ruby_top: f32,
    presence: Presence,
}

/// One piece of plain text, placed and styled.
struct PlainText<'a> {
    text: &'a str,
    top: f32,
    size: f32,
    color: Color,
    layer: Layer,
    max_width: f32,
    align: Align,
    /// Strength of everything drawn for it, shadow and outline included.
    alpha: f32,
}

/// Where one lyric column sits and how it is timed.
struct VerticalLineSlot<'a> {
    line: &'a Line,
    index: usize,
    /// Right edge of the column at the line's full size.
    right: f32,
    time_ms: i64,
    max_height: f32,
    karaoke: bool,
    /// Centre of the ruby column, to the right of the base glyphs.
    ruby_center: f32,
    presence: Presence,
}

/// One piece of plain text drawn as a vertical column.
struct VerticalPlainText<'a> {
    text: &'a str,
    /// Right edge of the column at its requested size.
    right: f32,
    size: f32,
    color: Color,
    layer: Layer,
    max_height: f32,
    align: Align,
    alpha: f32,
    /// Along-column offset of a line sliding into place.
    slide: f32,
}

/// How much of a line is there at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Presence {
    /// Strength of the line and of everything that belongs to it.
    alpha: f32,
    /// How far below its place it still is.
    dy: f32,
}

/// How strong a backing vocal is drawn, against a line of the lead.
const BACKING_STRENGTH: f32 = 0.6;

/// The smallest size text is drawn at, however long the line.
const SMALLEST_PX: f32 = 8.0;

/// Whether there is anything to sing in this line.
fn has_words(line: &Line) -> bool {
    !line.text.trim().is_empty()
}

impl Scene {
    pub fn glyph_count(&self) -> usize {
        self.cmds
            .iter()
            .filter(|c| matches!(c, Cmd::Glyph { .. }))
            .count()
    }

    pub fn glyphs_in(&self, layer: Layer) -> Vec<&Cmd> {
        self.cmds
            .iter()
            .filter(|c| match c {
                Cmd::Glyph { layer: l, .. } => *l == layer,
                Cmd::Rect { .. }
                | Cmd::Panel { .. }
                | Cmd::Sprite { .. }
                | Cmd::Backdrop { .. } => false,
            })
            .collect()
    }

    /// Stable textual form used by golden tests and by `--digest` in the CLI.
    ///
    /// Everything a backend draws is in it, down to the sung colour, how far the
    /// wipe is and the ramp under it.
    pub fn digest(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "scene {}x{} t={} line={}\n",
            self.width,
            self.height,
            self.time_ms,
            self.line_index
                .map(|i| i.to_string())
                .unwrap_or_else(|| "-".into())
        ));
        for cmd in &self.cmds {
            match cmd {
                Cmd::Backdrop {
                    opacity,
                    blur,
                    scrim,
                } => out.push_str(&format!(
                    "backdrop {:.2} {:.1} {:.2}\n",
                    opacity, blur, scrim
                )),
                Cmd::Rect { rect, color } => out.push_str(&format!(
                    "rect {:.1} {:.1} {:.1} {:.1} {:.2} {:.2} {:.2} {:.2}\n",
                    rect.x, rect.y, rect.w, rect.h, color.r, color.g, color.b, color.a
                )),
                Cmd::Sprite {
                    rect,
                    at,
                    image,
                    opacity,
                    pose,
                } => {
                    out.push_str(&format!(
                        "sprite {image} {:.1} {:.1} {:.1} {:.1} {:.2}",
                        rect.x, rect.y, rect.w, rect.h, opacity
                    ));
                    if rect.w == 0.0 || rect.h == 0.0 {
                        out.push_str(&format!(" at {:.2} {:.2}", at.0, at.1));
                    }
                    if let Some(p) = pose {
                        out.push_str(&format!(" pose {:.3} {:.3} {:.4} {:.3} {:.3}",
                            p.pivot.0, p.pivot.1, p.radians, p.scale, p.brightness));
                    }
                    out.push('\n');
                }
                Cmd::Panel {
                    rect,
                    radius,
                    fill,
                    border,
                    border_px,
                } => out.push_str(&format!(
                    "panel {:.1} {:.1} {:.1} {:.1} r={:.1} {:.2} {:.2} {:.2} {:.2} b={:.2} {:.2} {:.2} {:.2} bp={:.1}\n",
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    radius,
                    fill.r,
                    fill.g,
                    fill.b,
                    fill.a,
                    border.r,
                    border.g,
                    border.b,
                    border.a,
                    border_px
                )),
                Cmd::Glyph {
                    rect,
                    ch,
                    color,
                    layer,
                    size_px,
                    wipe,
                    stroke_px,
                    gradient,
                    orientation,
                } => {
                    let colour = |color: &Color| {
                        format!(
                            "{:.2} {:.2} {:.2} {:.2}",
                            color.r, color.g, color.b, color.a
                        )
                    };
                    let wipe = match wipe {
                        Some(wipe) => {
                            format!("{:.1} {:.1} {}", wipe.x, wipe.feather, colour(&wipe.sung))
                        }
                        None => "none".to_string(),
                    };
                    let ramp = match gradient {
                        Some(ramp) => format!(
                            "{:.1} {:.1} {} {}",
                            ramp.x0,
                            ramp.x1,
                            colour(&ramp.from),
                            colour(&ramp.to)
                        ),
                        None => "none".to_string(),
                    };
                    let orientation = match orientation {
                        GlyphOrientation::Horizontal => "",
                        GlyphOrientation::Vertical => " flow vertical",
                        GlyphOrientation::VerticalRotated => " flow vertical-rotated",
                    };
                    out.push_str(&format!(
                        "glyph {:?} {:?} {:.1} {:.1} {:.1} {:.1} {} {:.1} {:.1} wipe {wipe} ramp {ramp}{orientation}\n",
                        layer,
                        ch,
                        rect.x,
                        rect.y,
                        rect.w,
                        rect.h,
                        colour(color),
                        size_px,
                        stroke_px
                    ));
                }
            }
        }
        out
    }
}

/// Builds scenes from a lyric document.
pub struct Builder<'a> {
    pub lyrics: &'a Lyrics,
    pub theme: &'a Theme,
    pub metrics: &'a dyn TextMetrics,
    pub width: u32,
    pub height: u32,
    pub notice: Option<&'a str>,
    pub audio: AudioLevels,
}

impl<'a> Builder<'a> {
    pub fn new(
        lyrics: &'a Lyrics,
        theme: &'a Theme,
        metrics: &'a dyn TextMetrics,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            lyrics,
            theme,
            metrics,
            width,
            height,
            notice: None,
            audio: AudioLevels::default(),
        }
    }

    pub fn with_audio(mut self, audio: AudioLevels) -> Self {
        self.audio = audio;
        self
    }

    fn glow(&self) -> f32 {
        (self.theme.glow + self.theme.beat_glow * self.audio.beat).clamp(0.0, 1.0)
    }

    /// Text to show while no line is active, e.g. why nothing resolved yet.
    pub fn with_notice(mut self, notice: Option<&'a str>) -> Self {
        self.notice = notice;
        self
    }

    /// Centre what was drawn from `first` on, if the theme wants that, and say
    /// how far it moved.
    ///
    /// The whole text block moves: words, particles and gap dots. What was drawn
    /// before `first`, the artwork and the panel, is full-frame by design.
    /// `top` and `bottom` are where the block was laid out rather than where its
    /// glyphs are, so a line that is still sliding in keeps sliding.
    fn centre(&self, scene: &mut Scene, first: usize, top: f32, bottom: f32) -> f32 {
        if !self.theme.center_vertically {
            return 0.0;
        }
        let offset = ((self.height as f32 - (bottom - top)) / 2.0 - top).round();
        shift_down(&mut scene.cmds[first..], offset);
        offset
    }

    /// What the theme says about one line, when it says anything.
    fn line_style(&self, index: usize) -> Option<&LineStyle> {
        self.theme
            .line_styles
            .iter()
            .find(|style| style.line == index)
    }

    /// How much of a line is there at `time_ms`.
    ///
    /// A line fades in over its first `fade_ms` and slides up into place; the
    /// timeline does not move, so nothing can arrive late. It stays after it ends,
    /// because `Cursor::active` keeps it, so a fade out is the only thing that
    /// retires it before the next one arrives.
    ///
    /// Its reading, translation and romanisation follow it: they are on screen for
    /// the line, not beside it.
    fn presence(&self, line: &Line, time_ms: i64) -> Presence {
        let mut presence = Presence {
            alpha: 1.0,
            dy: 0.0,
        };
        if line.role.is_background() {
            presence.alpha = BACKING_STRENGTH;
        }
        let Some(transition) = self.theme.transition else {
            return presence;
        };
        if transition.fade_ms > 0 {
            let age = (time_ms - line.start_ms).clamp(0, transition.fade_ms as i64) as f32;
            let progress = age / transition.fade_ms as f32;
            presence.alpha *= progress;
            presence.dy = transition.slide_px * (1.0 - progress);
        }
        if transition.out_ms > 0 && time_ms > line.end_ms {
            let age = (time_ms - line.end_ms).min(transition.out_ms as i64) as f32;
            presence.alpha *= 1.0 - age / transition.out_ms as f32;
        }
        presence
    }

    /// The type size of a line while it is sung: its own, or the theme's.
    fn line_px(&self, index: usize) -> f32 {
        self.line_style(index)
            .and_then(|style| style.font_px)
            .unwrap_or(self.theme.font_px)
            .clamp(SMALLEST_PX, 400.0)
    }

    /// The size `text` is drawn at: `size_px`, or less when it would be wider than
    /// `max_width`, the room between the margins. The caller keeps the box of the
    /// full size, so a long line moves nothing around it.
    fn fitted_px(&self, text: &str, size_px: f32, max_width: f32) -> f32 {
        let width = |size: f32| -> f32 {
            text.chars()
                .map(|ch| self.metrics.advance_px(ch, size))
                .sum()
        };
        let natural = width(size_px);
        if natural <= max_width || !natural.is_finite() {
            return size_px;
        }
        let mut size = size_px * max_width / natural;
        // An advance does not quite follow the size, since thickened strokes add a
        // little to it. Scaling once more by the remaining ratio takes up the rest.
        let fitted = width(size);
        if fitted > max_width {
            size *= max_width / fitted;
        }
        size.max(SMALLEST_PX.min(size_px))
    }

    /// Build the scene for `time_ms`, advancing `cursor` in place.
    pub fn build(&self, time_ms: i64, cursor: &mut Cursor) -> Scene {
        if self.theme.writing_mode == WritingMode::Vertical
            && supports_vertical_layout_with(
                self.lyrics,
                self.theme.translation_px > 0.0,
                self.theme.romanization_px > 0.0,
            )
        {
            return self.build_vertical(time_ms, cursor);
        }
        let (mut scene, under_index) = self.begin_scene(time_ms);

        scene.line_index = cursor.active(&self.lyrics.lines, time_ms);
        let gap = self.interlude_gap(time_ms);
        // A blank line only marks a gap: the dots take its place.
        let line = scene.line_index.map(|idx| (idx, &self.lyrics.lines[idx]));
        let Some((idx, line)) = line.filter(|(_, line)| !gap || has_words(line)) else {
            // Between lines: the dots say "waiting", the notice says "nothing to
            // show". A gap shorter than a breath gets neither.
            let top = self.height as f32 * self.theme.anchor;
            let bottom = if gap {
                self.push_interlude(&mut scene, time_ms, top)
            } else {
                self.push_notice(&mut scene, top)
            };
            self.centre(&mut scene, under_index, top, bottom);
            self.decorate(&mut scene, under_index, None, None);
            return scene;
        };

        let width_px = self.width as f32;
        let margin = self.theme.margin_px.max(0.0);
        let max_width = (width_px - margin * 2.0).max(1.0);
        // A line with a size of its own takes the room that size needs, so what
        // follows it neither touches it nor leaves a hole.
        let font_px = self.line_px(idx);
        let line_h = self.metrics.line_height_px(font_px);
        let block_top = self.height as f32 * self.theme.anchor;
        let mut y = block_top;

        let presence = self.presence(line, time_ms);
        let overhang = self.overhang(line, line_h, time_ms);
        let ruby_px = ruby_px(font_px);
        let ruby_h = if line.ruby.is_empty() {
            0.0
        } else {
            self.metrics.line_height_px(ruby_px) + self.theme.line_gap_px * 0.1 + overhang
        };
        let mut line_top = y + ruby_h;
        self.push_line(
            &mut scene,
            LineSlot {
                line,
                index: idx,
                top: line_top,
                time_ms,
                max_width,
                karaoke: true,
                ruby_top: y,
                presence,
            },
        );
        y += ruby_h;

        y += line_h + overhang;

        let translation = line.translation.as_deref().filter(|t| !t.is_empty());
        if let Some(translation) = translation.filter(|_| self.theme.translation_px > 0.0) {
            let th = self.metrics.line_height_px(self.theme.translation_px);
            y += self.theme.line_gap_px * 0.35;
            let color = self.theme.translation.with_alpha(
                self.theme.translation.a * self.theme.translation_opacity.clamp(0.0, 1.0),
            );
            self.push_plain(
                &mut scene,
                PlainText {
                    text: translation,
                    top: y + presence.dy,
                    size: self.theme.translation_px,
                    color,
                    layer: Layer::Translation,
                    max_width,
                    align: self.align_for(line.role),
                    alpha: presence.alpha,
                },
            );
            y += th;
        }

        // Romanisation sits under the translation, smaller and fainter; a style
        // that names no size for it leaves the default one.
        if self.theme.romanization_px > 0.0 {
            if let Some(romanization) = line.romanization.as_deref().filter(|t| !t.is_empty()) {
                let rh = self.metrics.line_height_px(self.theme.romanization_px);
                y += self.theme.line_gap_px * 0.2;
                let color = self.theme.translation.with_alpha(
                    self.theme.translation.a * self.theme.romanization_opacity.clamp(0.0, 1.0),
                );
                self.push_plain(
                    &mut scene,
                    PlainText {
                        text: romanization,
                        top: y + presence.dy,
                        size: self.theme.romanization_px,
                        color,
                        layer: Layer::Translation,
                        max_width,
                        align: self.align_for(line.role),
                        alpha: presence.alpha,
                    },
                );
                y += rh;
            }
        }

        // In a long gap the dots replace the preview line: the next line is far
        // enough away that showing it early reads as a countdown, and two
        // "something is coming" signals in one place is one too many.
        for offset in 1..=self.theme.lines_ahead {
            if gap {
                break;
            }
            let Some(next) = self.lyrics.lines.get(idx + offset) else {
                break;
            };
            if !has_words(next) {
                continue;
            }
            y += self.theme.line_gap_px;
            self.push_plain(
                &mut scene,
                PlainText {
                    text: &next.text,
                    top: y,
                    size: self.theme.font_px,
                    color: self.theme.idle,
                    layer: Layer::Text,
                    max_width,
                    align: self.theme.align,
                    alpha: 1.0,
                },
            );
            y += self.metrics.line_height_px(self.theme.font_px);
        }

        if gap {
            let dots_top = y + self.theme.line_gap_px * 0.5;
            y = self.push_interlude(&mut scene, time_ms, dots_top);
        }
        // Without a reading above the line, the overhang there is part of the block
        // as well, or the line would sit too high.
        let above = if line.ruby.is_empty() { overhang } else { 0.0 };
        line_top += self.centre(&mut scene, under_index, block_top - above, y);

        // Decorations are laid out once the text boxes exist: the active line
        // sits at `line_top`, the block runs from there to the frame's bottom.
        let line_rect = Rect::new(
            margin,
            line_top,
            (self.width as f32 - margin * 2.0).max(1.0),
            line_h,
        );
        let block_rect = Rect::new(
            margin,
            line_top,
            (self.width as f32 - margin * 2.0).max(1.0),
            (self.height as f32 - line_top).max(1.0),
        );
        self.decorate(&mut scene, under_index, Some((line_rect, block_rect)), None);
        scene
    }

    /// The frame with its artwork request and panel, before any text.
    fn begin_scene(&self, time_ms: i64) -> (Scene, usize) {
        let mut scene = Scene {
            width: self.width,
            height: self.height,
            time_ms,
            line_index: None,
            cmds: Vec::new(),
        };

        if self.theme.artwork {
            scene.cmds.push(Cmd::Backdrop {
                opacity: 1.0,
                blur: self.theme.artwork_blur,
                scrim: self.theme.artwork_scrim,
            });
        }

        // Under-text sprites go above the panel and below the glyphs; the
        // panel's index is the insertion point.
        let mut under_index = scene.cmds.len();
        if let Some(backdrop) = self.theme.backdrop {
            let rect = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
            let border = self.theme.panel_border.unwrap_or(Color::TRANSPARENT);
            let border_px = if self.theme.panel_border.is_some() {
                self.theme.panel_border_px
            } else {
                0.0
            };
            if self.theme.panel_radius > 0.0 || border_px > 0.0 {
                scene.cmds.push(Cmd::Panel {
                    rect,
                    radius: self.theme.panel_radius,
                    fill: backdrop,
                    border,
                    border_px,
                });
            } else {
                scene.cmds.push(Cmd::Rect {
                    rect,
                    color: backdrop,
                });
            }
            under_index = scene.cmds.len();
        }
        (scene, under_index)
    }

    /// How far a character moves down the column at `size_px`.
    ///
    /// CJK glyphs use their own advance, which is one em wide. A digit is drawn
    /// upright in a full em cell even though its horizontal advance is narrower,
    /// so numbers keep the rhythm of the kana around them.
    fn vertical_advance_px(&self, ch: char, size_px: f32) -> f32 {
        if is_wide(ch) || ch.is_whitespace() {
            self.metrics.advance_px(ch, size_px)
        } else {
            size_px
        }
    }

    /// The size one column of `text` is drawn at: `size_px`, or less when the
    /// column would run past `max_height`, the room between the margins.
    fn fitted_px_vertical(&self, text: &str, size_px: f32, max_height: f32) -> f32 {
        let height = |size: f32| -> f32 {
            text.chars()
                .map(|ch| self.vertical_advance_px(ch, size))
                .sum()
        };
        let natural = height(size_px);
        if natural <= max_height || !natural.is_finite() {
            return size_px;
        }
        let mut size = size_px * max_height / natural;
        let fitted = height(size);
        if fitted > max_height {
            size *= max_height / fitted;
        }
        size.max(SMALLEST_PX.min(size_px))
    }

    /// Centre what was drawn, across the frame rather than down it.
    fn centre_across(&self, scene: &mut Scene, first: usize, right: f32, left: f32) -> f32 {
        if !self.theme.center_vertically && self.theme.vertical.is_none() {
            return 0.0;
        }
        let offset = ((self.width as f32 - (right - left)) / 2.0 - left).round();
        shift_across(&mut scene.cmds[first..], offset);
        offset
    }

    fn vertical_margin(&self) -> f32 {
        match self.theme.vertical.and_then(|v| v.margin_pct) {
            Some(pct) => self.height as f32 * pct.clamp(0.0, 49.0) / 100.0,
            None => self.theme.margin_px.max(0.0),
        }
    }

    /// Where the glyphs of one vertical column start and end along its length.
    fn start_y(&self, total: f32, max_height: f32, align: Align) -> f32 {
        let margin = self.vertical_margin();
        let inner = max_height.min(total.max(1.0));
        let top = (self.height as f32 - inner) * 0.5;
        match align {
            // Left and right are the start and end of the inline axis, which in
            // vertical writing is the top and bottom of the column.
            Align::Left => margin,
            Align::Right => self.height as f32 - margin - total,
            Align::Center => top + (inner - total) * 0.5,
        }
    }

    /// Build a frame in vertical writing: columns read top to bottom and the
    /// active column is the rightmost, with preview columns to its left.
    fn build_vertical(&self, time_ms: i64, cursor: &mut Cursor) -> Scene {
        let vertical = self.theme.vertical.unwrap_or_default();
        let (mut scene, under_index) = self.begin_scene(time_ms);
        scene.line_index = cursor.active(&self.lyrics.lines, time_ms);
        let gap = self.interlude_gap(time_ms);
        let line = scene.line_index.map(|idx| (idx, &self.lyrics.lines[idx]));
        let Some((idx, line)) = line.filter(|(_, line)| !gap || has_words(line)) else {
            if gap {
                let right = self.width as f32 * self.theme.anchor;
                let left = self.push_vertical_interlude(&mut scene, time_ms, right);
                self.centre_across(&mut scene, under_index, right, left);
            } else {
                // A notice is interface text rather than a lyric; it keeps the
                // horizontal face even when the lyric will be vertical.
                let top = self.height as f32 * self.theme.anchor;
                let bottom = self.push_notice(&mut scene, top);
                self.centre(&mut scene, under_index, top, bottom);
            }
            self.decorate(&mut scene, under_index, None, self.theme.vertical);
            return scene;
        };

        let margin = self.vertical_margin();
        let max_height = (self.height as f32 - margin * 2.0).max(1.0);
        let font_px = self.line_px(idx);
        let line_h = self.metrics.line_height_px(font_px);
        let presence = self.presence(line, time_ms);
        let overhang = self.overhang(line, line_h, time_ms);
        let small_ruby_px = ruby_px(font_px);
        let ruby_line_h = self.metrics.line_height_px(small_ruby_px);
        let ruby_w = if line.ruby.is_empty() {
            0.0
        } else {
            ruby_line_h + self.theme.line_gap_px * 0.1 + overhang
        };
        let duet_left = line.role == Role::DuetLeft;
        let duet_right = line.role == Role::DuetRight;
        let anchor_right = self.width as f32 * self.theme.anchor;
        let side_margin = self.theme.margin_px.max(0.0);
        // A duet line hugs the physical side of its singer, as it does in
        // horizontal writing. A left singer's columns run inward to the right;
        // every other block runs right to left.
        let (base_right, right_extent) = if duet_left {
            let base_left = side_margin + overhang;
            let base_right = base_left + line_h;
            (
                base_right,
                base_right
                    + if line.ruby.is_empty() {
                        overhang
                    } else {
                        ruby_w
                    },
            )
        } else if duet_right {
            let outer = (self.width as f32 - side_margin).max(0.0);
            if line.ruby.is_empty() {
                let base_right = outer - overhang;
                (base_right, base_right + overhang)
            } else {
                (outer - ruby_w, outer)
            }
        } else if line.ruby.is_empty() {
            // The enlarged glyph reaches past the right edge of its column too.
            (anchor_right, anchor_right + overhang)
        } else {
            (anchor_right - ruby_w, anchor_right)
        };
        let ruby_center = base_right + self.theme.line_gap_px * 0.1 + overhang + ruby_line_h * 0.5;
        self.push_vertical_line(
            &mut scene,
            VerticalLineSlot {
                line,
                index: idx,
                right: base_right,
                time_ms,
                max_height,
                karaoke: true,
                ruby_center,
                presence,
            },
        );
        // `edge` moves away from the active column as each following column is
        // placed: leftwards normally, rightwards for a duet-left line.
        let mut edge = if duet_left {
            right_extent
        } else {
            base_right - line_h - overhang
        };

        let translation = line.translation.as_deref().filter(|t| !t.is_empty());
        if let Some(translation) = translation.filter(|_| self.theme.translation_px > 0.0) {
            let th = self.metrics.line_height_px(self.theme.translation_px);
            let color = self.theme.translation.with_alpha(
                self.theme.translation.a * self.theme.translation_opacity.clamp(0.0, 1.0),
            );
            let right = if duet_left {
                edge += self.theme.line_gap_px * 0.35;
                edge += th;
                edge
            } else {
                edge -= self.theme.line_gap_px * 0.35;
                edge
            };
            self.push_vertical_plain(
                &mut scene,
                VerticalPlainText {
                    text: translation,
                    right,
                    size: self.theme.translation_px,
                    color,
                    layer: Layer::Translation,
                    max_height,
                    align: self.theme.align,
                    alpha: presence.alpha,
                    slide: presence.dy,
                },
            );
            if !duet_left {
                edge -= th;
            }
        }

        if self.theme.romanization_px > 0.0 {
            if let Some(romanization) = line.romanization.as_deref().filter(|t| !t.is_empty()) {
                let rh = self.metrics.line_height_px(self.theme.romanization_px);
                let color = self.theme.translation.with_alpha(
                    self.theme.translation.a * self.theme.romanization_opacity.clamp(0.0, 1.0),
                );
                let right = if duet_left {
                    edge += self.theme.line_gap_px * 0.2;
                    edge += rh;
                    edge
                } else {
                    edge -= self.theme.line_gap_px * 0.2;
                    edge
                };
                self.push_vertical_plain(
                    &mut scene,
                    VerticalPlainText {
                        text: romanization,
                        right,
                        size: self.theme.romanization_px,
                        color,
                        layer: Layer::Translation,
                        max_height,
                        align: self.theme.align,
                        alpha: presence.alpha,
                        slide: presence.dy,
                    },
                );
                if !duet_left {
                    edge -= rh;
                }
            }
        }

        for offset in 1..=vertical.lines_ahead.unwrap_or(self.theme.lines_ahead) {
            if gap {
                break;
            }
            let Some(next) = self.lyrics.lines.get(idx + offset) else {
                break;
            };
            if !has_words(next) {
                continue;
            }
            let column_w = self.metrics.line_height_px(self.theme.font_px);
            let right = if duet_left {
                edge += self.theme.line_gap_px;
                edge += column_w;
                edge
            } else {
                edge -= self.theme.line_gap_px;
                edge
            };
            self.push_vertical_plain(
                &mut scene,
                VerticalPlainText {
                    text: &next.text,
                    right,
                    size: self.theme.font_px,
                    color: self.theme.idle,
                    layer: Layer::Text,
                    max_height,
                    align: self.theme.align,
                    alpha: 1.0,
                    slide: 0.0,
                },
            );
            if !duet_left {
                edge -= column_w;
            }
        }

        if gap {
            if duet_left {
                let size = (self.theme.font_px * 0.22).clamp(5.0, 48.0);
                let dots_right = edge + self.theme.line_gap_px * 0.5 + size;
                self.push_vertical_interlude(&mut scene, time_ms, dots_right);
                edge = dots_right;
            } else {
                let dots_right = edge - self.theme.line_gap_px * 0.5;
                edge = self.push_vertical_interlude(&mut scene, time_ms, dots_right);
            }
        }
        let offset = if duet_left || duet_right {
            0.0
        } else {
            self.centre_across(&mut scene, under_index, right_extent, edge)
        };
        let line_left = base_right - line_h + offset;
        let line_rect = Rect::new(line_left, margin, line_h, max_height);
        let block_rect = if duet_left {
            Rect::new(
                line_left,
                margin,
                (self.width as f32 - line_left).max(1.0),
                max_height,
            )
        } else {
            Rect::new(0.0, margin, (line_left + line_h).max(1.0), max_height)
        };
        self.decorate(
            &mut scene,
            under_index,
            Some((line_rect, block_rect)),
            self.theme.vertical,
        );
        scene
    }

    /// Draw one column of plain text, such as a translation or a preview line.
    fn push_vertical_plain(&self, scene: &mut Scene, plain: VerticalPlainText<'_>) {
        let VerticalPlainText {
            text,
            right,
            size,
            color,
            layer,
            max_height,
            align,
            alpha,
            slide,
        } = plain;
        let column_w = self.metrics.line_height_px(size);
        let fitted = self.fitted_px_vertical(text, size, max_height);
        let advances: Vec<f32> = text
            .chars()
            .map(|ch| self.vertical_advance_px(ch, fitted))
            .collect();
        let total: f32 = advances.iter().sum();
        let center_x = right - column_w * 0.5;
        let y0 = self.start_y(total, max_height, align) + slide;
        let colors = vec![color; text.chars().count()];
        self.emit_vertical_text(
            scene, text, &advances, center_x, y0, fitted, &colors, layer, 0.5, None, false, None,
            alpha,
        );
    }

    /// Draw the active line as one vertical column, with its ruby column to the
    /// right when the line carries readings.
    fn push_vertical_line(&self, scene: &mut Scene, slot: VerticalLineSlot<'_>) {
        let VerticalLineSlot {
            line,
            index,
            right,
            time_ms,
            max_height,
            karaoke,
            ruby_center,
            presence,
        } = slot;
        if line.text.is_empty() {
            return;
        }
        let style = self.line_style(index);
        let full = self.line_px(index);
        let column_w = self.metrics.line_height_px(full);
        let size = self.fitted_px_vertical(&line.text, full, max_height);
        let center_x = right - column_w * 0.5;
        let scales = if karaoke {
            self.emphasis_scales(line, time_ms)
        } else {
            None
        };
        let scale_at = |index: usize| scales.as_ref().map(|values| values[index]).unwrap_or(1.0);
        let advances: Vec<f32> = line
            .text
            .chars()
            .enumerate()
            .map(|(index, ch)| self.vertical_advance_px(ch, size * scale_at(index)))
            .collect();
        let total: f32 = advances.iter().sum();
        let align = self.theme.align;
        let y0 = self.start_y(total, max_height, align) + presence.dy;

        let count = line.text.chars().count();
        let (colors, wipe) = if karaoke {
            let states = self.glyph_states(line, time_ms);
            let local: f32 = advances
                .iter()
                .zip(states.iter())
                .map(|(advance, state)| advance * state)
                .sum();
            let feather = (size * self.theme.wipe_feather).max(0.0);
            let wipe = Wipe {
                x: y0 + wipe_offset(local, total, feather),
                feather,
                sung: style
                    .and_then(|style| style.sung)
                    .unwrap_or(self.theme.sung),
            };
            let unsung = style
                .and_then(|style| style.unsung)
                .unwrap_or(self.theme.unsung);
            let mut colors = vec![unsung; count];
            if let Some(emphasis) = self.theme.emphasis {
                if let Some(focus) = self.emphasis_focus(line, time_ms) {
                    for (index, color) in colors.iter_mut().enumerate() {
                        if index != focus {
                            *color = color.with_alpha(color.a * emphasis.neighbour_opacity);
                        }
                    }
                }
            }
            (colors, Some(wipe))
        } else {
            (vec![self.theme.idle; count], None)
        };

        self.emit_vertical_text(
            scene,
            &line.text,
            &advances,
            center_x,
            y0,
            size,
            &colors,
            Layer::Text,
            1.0,
            wipe,
            karaoke,
            scales.as_deref(),
            presence.alpha,
        );
        self.push_emit(
            scene,
            line,
            Rect::new(center_x - column_w * 0.5, y0, column_w, total),
            time_ms,
        );
        if !line.ruby.is_empty() {
            let small = ruby_px(size);
            self.push_vertical_ruby(
                scene,
                line,
                &advances,
                ruby_center,
                y0,
                small,
                presence.alpha,
            );
        }
    }

    /// Draw furigana beside the base column, as their own small vertical column
    /// centred on the run of characters each reading annotates.
    #[allow(clippy::too_many_arguments)]
    fn push_vertical_ruby(
        &self,
        scene: &mut Scene,
        line: &Line,
        advances: &[f32],
        center_x: f32,
        y0: f32,
        size: f32,
        alpha: f32,
    ) {
        let colour = self.theme.translation;
        for ruby in &line.ruby {
            let start = ruby.start.min(advances.len());
            let end = (ruby.start + ruby.len).min(advances.len());
            if end <= start {
                continue;
            }
            let span: f32 = advances[start..end].iter().sum();
            let run_start: f32 = advances[..start].iter().sum();
            let reading: Vec<char> = ruby.reading.chars().collect();
            let radv: Vec<f32> = reading
                .iter()
                .map(|ch| self.vertical_advance_px(*ch, size))
                .collect();
            let length: f32 = radv.iter().sum();
            let mut y = y0 + run_start + (span - length) * 0.5;
            if length > span {
                y = y0 + run_start;
            }
            let colours = vec![colour; reading.len()];
            self.emit_vertical_text(
                scene,
                &ruby.reading,
                &radv,
                center_x,
                y,
                size,
                &colours,
                Layer::Translation,
                1.0,
                None,
                false,
                None,
                alpha,
            );
        }
    }

    /// The gap dots stacked down a column, to the left of the lyric columns.
    /// `right` is the column's right edge; returns its left edge.
    fn push_vertical_interlude(&self, scene: &mut Scene, time_ms: i64, right: f32) -> f32 {
        let interlude = self.theme.interlude.unwrap_or_default();
        let dots = interlude.dots.clamp(1, 8);
        let size = (self.theme.font_px * 0.22).clamp(5.0, 48.0);
        let spread = size * 2.0;
        let total = spread * (dots as f32 - 1.0) + size;
        let centre = self.height as f32 * 0.5;
        let period = interlude.period_ms.max(120);
        let phase = (time_ms.rem_euclid(period as i64)) as f32 / period as f32;
        let x = right - size;
        for index in 0..dots {
            let offset = index as f32 * 0.18;
            let wave = ((phase - offset) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
            let alpha = 0.35 + 0.65 * wave;
            let y = centre - total * 0.5 + index as f32 * spread;
            scene.cmds.push(Cmd::Panel {
                rect: Rect::new(x, y, size, size),
                radius: size * 0.5,
                fill: self.theme.idle.with_alpha(self.theme.idle.a * alpha),
                border: Color::TRANSPARENT,
                border_px: 0.0,
            });
        }
        x
    }

    /// The vertical counterpart of [`Self::emit_text`]: glyphs stacked down a
    /// column, with the shadow, outline and glow passes following the same
    /// cells. `advances` are the cell heights at the possibly emphasised size.
    #[allow(clippy::too_many_arguments)]
    fn emit_vertical_text(
        &self,
        scene: &mut Scene,
        text: &str,
        advances: &[f32],
        center_x: f32,
        y0: f32,
        size: f32,
        colors: &[Color],
        layer: Layer,
        shadow_strength: f32,
        wipe: Option<Wipe>,
        glow: bool,
        scales: Option<&[f32]>,
        alpha: f32,
    ) {
        let scale_at = |index: usize| scales.map(|values| values[index]).unwrap_or(1.0);
        // The top of each character's cell, walking down the column.
        let mut tops = Vec::with_capacity(advances.len());
        let mut cursor = y0;
        for advance in advances {
            tops.push(cursor);
            cursor += *advance;
        }
        let glyph = |index: usize,
                     ch: char,
                     ox: f32,
                     oy: f32,
                     scale: f32|
         -> (Rect, f32, GlyphOrientation) {
            let glyph_size = size * scale;
            let draw_w = self.metrics.advance_px(ch, glyph_size);
            let line_h = self.metrics.line_height_px(glyph_size);
            let cell_h = advances[index];
            let cell_top = tops[index];
            let form = vertical_form(ch);
            let (dx, dy) = match form {
                VerticalForm::TopRight => (glyph_size * 0.42, -glyph_size * 0.42),
                VerticalForm::Upright | VerticalForm::Rotated => (0.0, 0.0),
            };
            let rect = Rect::new(
                center_x - draw_w * 0.5 + dx + ox,
                cell_top + (cell_h - line_h) * 0.5 + dy + oy,
                draw_w,
                line_h,
            );
            let orientation = match form {
                VerticalForm::Rotated => GlyphOrientation::VerticalRotated,
                VerticalForm::Upright | VerticalForm::TopRight => GlyphOrientation::Vertical,
            };
            (rect, glyph_size, orientation)
        };

        // A halo around the sung part only, as in horizontal writing.
        if glow && self.glow() > 0.0 {
            let colour = wipe.map(|w| w.sung).unwrap_or(self.theme.sung);
            let colour = colour.with_alpha(self.glow() * 0.25 * alpha);
            let radius = (size * 0.09).max(1.0);
            let rings = [
                (ring_offsets(radius * 2.0), 0.4),
                (ring_offsets(radius), 1.0),
            ];
            for (offsets, weight) in rings {
                let tint = colour.with_alpha(colour.a * weight);
                let wipe = wipe.map(|wipe| Wipe { sung: tint, ..wipe });
                let color = match wipe {
                    Some(_) => tint.with_alpha(0.0),
                    None => tint,
                };
                for (ox, oy) in offsets {
                    for (index, ch) in text.chars().enumerate() {
                        let scale = scale_at(index);
                        let near = scale.min(1.0);
                        let (rect, glyph_size, orientation) =
                            glyph(index, ch, ox * near, oy * near, scale);
                        scene.cmds.push(Cmd::Glyph {
                            rect,
                            ch,
                            color,
                            layer: Layer::Shadow,
                            size_px: glyph_size,
                            wipe,
                            stroke_px: 0.0,
                            gradient: None,
                            orientation,
                        });
                    }
                }
            }
        }

        if let Some(shadow) = self.theme.shadow {
            let color = Color::rgba(
                shadow.color.r,
                shadow.color.g,
                shadow.color.b,
                shadow.color.a * shadow_strength * alpha,
            );
            for (ox, oy) in shadow_offsets(shadow) {
                for (index, ch) in text.chars().enumerate() {
                    let scale = scale_at(index);
                    let (rect, glyph_size, orientation) = glyph(index, ch, ox, oy, scale);
                    scene.cmds.push(Cmd::Glyph {
                        rect,
                        ch,
                        color,
                        layer: Layer::Shadow,
                        size_px: glyph_size,
                        wipe: None,
                        stroke_px: 0.0,
                        gradient: None,
                        orientation,
                    });
                }
            }
        }

        if let Some(outline) = self.theme.outline {
            let share = (size / self.theme.font_px.max(1.0)).min(1.0);
            let width = outline.px.max(0.0) * share;
            if width > 0.0 && outline.color.a > 0.0 {
                for (index, ch) in text.chars().enumerate() {
                    let scale = scale_at(index);
                    let (rect, glyph_size, orientation) = glyph(index, ch, 0.0, 0.0, scale);
                    scene.cmds.push(Cmd::Glyph {
                        rect,
                        ch,
                        color: outline.color.with_alpha(outline.color.a * alpha),
                        layer,
                        size_px: glyph_size,
                        wipe: None,
                        stroke_px: width,
                        gradient: None,
                        orientation,
                    });
                }
            }
        }

        // The ramp runs down the column: `x0`/`x1` of the gradient are its top
        // and bottom, which the renderer samples by y for vertical glyphs.
        let total: f32 = advances.iter().sum();
        let gradient = self.theme.gradient.map(|(from, to)| Gradient {
            from: from.with_alpha(from.a * alpha),
            to: to.with_alpha(to.a * alpha),
            x0: y0,
            x1: y0 + total,
        });
        for (index, (ch, color)) in text.chars().zip(colors.iter()).enumerate() {
            let scale = scale_at(index);
            let (rect, glyph_size, orientation) = glyph(index, ch, 0.0, 0.0, scale);
            scene.cmds.push(Cmd::Glyph {
                rect,
                ch,
                color: color.with_alpha(color.a * alpha),
                layer,
                size_px: glyph_size,
                wipe: wipe.map(|wipe| Wipe {
                    sung: wipe.sung.with_alpha(wipe.sung.a * alpha),
                    ..wipe
                }),
                stroke_px: 0.0,
                gradient,
                orientation,
            });
        }
    }

    /// Place the pictures of the package. `text` is the box of the line and that of
    /// the block: what hangs on them comes and goes with the words, while the
    /// pictures of the frame stay as long as the frame does.
    fn decorate(
        &self,
        scene: &mut Scene,
        under_index: usize,
        text: Option<(Rect, Rect)>,
        vertical: Option<VerticalLayout>,
    ) {
        let frame = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
        let vertical = vertical.unwrap_or_default();
        let shrink = self.decoration_scale(vertical.frame_px.or(self.theme.decorations_frame_px));
        // A falling leaf travels the height of a portrait frame even though
        // its picture still scales uniformly. Paths use the original design.
        let flight_scale = self
            .theme
            .decorations_frame_px
            .filter(|&(w, h)| vertical.fit_flights && w > 0.0 && h > 0.0)
            .map(|(w, h)| (frame.w / w, frame.h / h));
        let mut under = Vec::new();
        for decoration in &self.theme.decorations {
            let place = match (decoration.place, text) {
                (PlaceBox::Frame | PlaceBox::Panel, _) => frame,
                (PlaceBox::Line, Some((line, _))) => line,
                (PlaceBox::Block, Some((_, block))) => block,
                (PlaceBox::Line | PlaceBox::Block, None) => continue,
            };
            // Zero means the picture's own size. The backend, which knows it, then
            // hangs the picture from the same point. The backend copies such a
            // picture pixel by pixel, so it keeps its size in a small frame, and
            // its offset too.
            let sized = decoration.size_px.0 > 0.0 || decoration.size_px.1 > 0.0;
            let scale = if sized { shrink } else { 1.0 };
            let width = decoration.size_px.0.max(0.0) * scale;
            let height = decoration.size_px.1.max(0.0) * scale;
            let (mut dx, mut dy) = decoration.offset_px;
            let mut path = (scale, scale);
            let mut opacity = decoration.opacity;
            if let Some(flight) = decoration.flight {
                let delay = i64::from(flight.delay_ms);
                if scene.time_ms < delay || flight.period_ms == 0 {
                    continue;
                }
                let age = (scene.time_ms - delay) % i64::from(flight.period_ms);
                if age == 0 || age >= i64::from(flight.duration_ms) {
                    continue;
                }
                let t = age as f32 / flight.duration_ms as f32;
                path = flight_scale.unwrap_or(path);
                dx += flight.travel_px.0 * t;
                dy += flight.travel_px.1 * t;
                opacity *= (t * 6.0).min(1.0).min((1.0 - t) * 3.0);
            }
            let x = place.x + (place.w - width) * decoration.at.0 + dx * path.0;
            let mut y = place.y + (place.h - height) * decoration.at.1 + dy * path.1;
            let pose = decoration.motion.map(|motion| {
                let (rise, pose) = motion.sample(scene.time_ms, self.audio);
                y -= rise * scale;
                pose
            });
            let cmd = Cmd::Sprite {
                rect: Rect::new(x, y, width, height),
                at: decoration.at,
                image: decoration.image,
                opacity,
                pose,
            };
            if decoration.over_text {
                scene.cmds.push(cmd);
            } else {
                under.push(cmd);
            }
        }
        scene.cmds.splice(under_index..under_index, under);
    }

    /// How large the decorations are drawn, against their `size_px`: as much smaller
    /// as the frame is than the one they were sized for, by the tighter of its width
    /// and its height, and never larger.
    fn decoration_scale(&self, frame_px: Option<(f32, f32)>) -> f32 {
        let Some((width, height)) = frame_px else {
            return 1.0;
        };
        let ratio = |have: u32, meant: f32| {
            if meant > 0.0 {
                have as f32 / meant
            } else {
                1.0
            }
        };
        let tighter = ratio(self.width, width).min(ratio(self.height, height));
        tighter.clamp(0.0, 1.0)
    }

    fn push_line(&self, scene: &mut Scene, slot: LineSlot<'_>) {
        let LineSlot {
            line,
            index,
            top,
            time_ms,
            max_width,
            karaoke,
            ruby_top,
            presence,
        } = slot;
        if line.text.is_empty() {
            return;
        }
        let style = self.line_style(index);
        let full = self.line_px(index);
        let h = self.metrics.line_height_px(full);
        let size = self.fitted_px(&line.text, full, max_width);
        let top = top + presence.dy;
        // The travelling emphasis scales one character and fades its neighbours;
        // the advances follow, so the line re-centres as the focus moves. The fit
        // above leaves the emphasis out, or the line would change size with it.
        let scales = if karaoke {
            self.emphasis_scales(line, time_ms)
        } else {
            None
        };
        let advance_for = |index: usize, ch: char| {
            let scale = scales.as_ref().map(|values| values[index]).unwrap_or(1.0);
            self.metrics.advance_px(ch, size * scale)
        };
        let advances: Vec<f32> = line
            .text
            .chars()
            .enumerate()
            .map(|(index, ch)| advance_for(index, ch))
            .collect();
        let total: f32 = advances.iter().sum();
        let align = self.align_for(line.role);
        let x0 = self.start_x(total, max_width, align);

        // Karaoke lines carry one boundary for the whole line: the base colour
        // is the unsung colour, and the wipe blends into the sung colour across
        // a band instead of stopping at a character edge.
        let count = line.text.chars().count();
        let (colors, wipe) = if karaoke {
            let states = self.glyph_states(line, time_ms);
            let local: f32 = advances
                .iter()
                .zip(states.iter())
                .map(|(advance, state)| advance * state)
                .sum();
            let feather = (size * self.theme.wipe_feather).max(0.0);
            let wipe = Wipe {
                x: x0 + wipe_offset(local, total, feather),
                feather,
                sung: style
                    .and_then(|style| style.sung)
                    .unwrap_or(self.theme.sung),
            };
            let unsung = style
                .and_then(|style| style.unsung)
                .unwrap_or(self.theme.unsung);
            let mut colors = vec![unsung; count];
            if let Some(emphasis) = self.theme.emphasis {
                if let Some(focus) = self.emphasis_focus(line, time_ms) {
                    for (index, color) in colors.iter_mut().enumerate() {
                        if index != focus {
                            *color = color.with_alpha(color.a * emphasis.neighbour_opacity);
                        }
                    }
                }
            }
            (colors, Some(wipe))
        } else {
            (vec![self.theme.idle; count], None)
        };

        self.emit_text(
            scene,
            &line.text,
            &advances,
            x0,
            top,
            size,
            h,
            &colors,
            Layer::Text,
            1.0,
            wipe,
            karaoke,
            scales.as_deref(),
            presence.alpha,
        );
        self.push_emit(scene, line, Rect::new(x0, top, total, h), time_ms);
        if !line.ruby.is_empty() {
            let top = ruby_top + presence.dy;
            let size = ruby_px(size);
            self.push_ruby(scene, line, &advances, x0, top, size, presence.alpha);
        }
    }

    /// The character index the emphasis is on, or `None` for a line without
    /// word timing.
    ///
    /// The focus moves when a syllable starts and then rests there: in the
    /// breath after it, and after the last one. Before the first one it already
    /// waits on it. A focus that ended with its syllable would throw the whole
    /// line back to full size in every gap.
    fn emphasis_focus(&self, line: &Line, time_ms: i64) -> Option<usize> {
        let mut focus = None;
        let mut start = 0;
        for syllable in &line.syllables {
            // Some sources write the space before its word, or time it alone.
            let letter = syllable.text.chars().position(|ch| !ch.is_whitespace());
            if let Some(letter) = letter {
                if focus.is_none() || syllable.start_ms <= time_ms {
                    focus = Some(start + letter);
                }
            }
            start += syllable.text.chars().count();
        }
        focus.filter(|index| *index < line.text.chars().count())
    }

    /// How far the enlarged character reaches past the line's own box, above it
    /// and below it: it is centred on the line.
    fn overhang(&self, line: &Line, line_h: f32, time_ms: i64) -> f32 {
        match self.theme.emphasis {
            Some(emphasis) if self.emphasis_focus(line, time_ms).is_some() => {
                (emphasis.scale.clamp(0.1, 4.0) - 1.0).max(0.0) * line_h * 0.5
            }
            _ => 0.0,
        }
    }

    /// Per-character scale for the travelling emphasis, or `None` when the theme
    /// has none or the line has no word timing to follow.
    fn emphasis_scales(&self, line: &Line, time_ms: i64) -> Option<Vec<f32>> {
        let emphasis = self.theme.emphasis?;
        let focus = self.emphasis_focus(line, time_ms)?;
        let neighbour = emphasis.neighbour_scale.clamp(0.1, 4.0);
        let mut scales = vec![neighbour; line.text.chars().count()];
        scales[focus] = emphasis.scale.clamp(0.1, 4.0);
        Some(scales)
    }

    /// The particles a line has already thrown off, as of `time_ms`.
    ///
    /// Every particle is a closed form of its age: the burst is deterministic, so
    /// a paused frame shows the same sparks as a playing one and nothing has to be
    /// simulated between frames.
    fn push_emit(&self, scene: &mut Scene, line: &Line, origin: Rect, time_ms: i64) {
        let Some(emit) = self.theme.emit else {
            return;
        };
        let age = time_ms - line.start_ms;
        if age < 0 || emit.count == 0 {
            return;
        }
        let longest = emit.lifetime_ms.0.max(emit.lifetime_ms.1) as i64;
        if age > longest {
            return;
        }
        let count = emit.count.min(512);
        for index in 0..count {
            let seed = hash_index(index);
            let lifetime = lerp_u32(emit.lifetime_ms, seed) as f32;
            if lifetime <= 0.0 || age as f32 > lifetime {
                continue;
            }
            let seconds = age as f32 / 1000.0;
            let progress = (age as f32 / lifetime).clamp(0.0, 1.0);
            let (vx_min, vx_max) = emit.velocity_px_s.0;
            let (vy_min, vy_max) = emit.velocity_px_s.1;
            let vx = lerp_f32(vx_min, vx_max, hash_unit(seed, 1));
            let vy = lerp_f32(vy_min, vy_max, hash_unit(seed, 2));
            // Particles leave from somewhere along the line rather than from one
            // point: a single origin reads as a firework, a spread reads as the
            // line shedding sparks.
            let x = origin.x + origin.w * hash_unit(seed, 5) + vx * seconds;
            let y = origin.y
                + origin.h * 0.4
                + vy * seconds
                + 0.5 * emit.gravity_px_s2 * seconds * seconds;
            let size = lerp_f32(
                0.05_f32.max(emit.size_px.0),
                0.05_f32.max(emit.size_px.1),
                hash_unit(seed, 3),
            );
            // The alpha falls with progress, which reads as a spark burning out.
            let alpha = emit.opacity.clamp(0.0, 1.0) * (1.0 - progress);
            if alpha <= 0.004 {
                continue;
            }
            scene.cmds.push(Cmd::Sprite {
                rect: Rect::new(x - size * 0.5, y - size * 0.5, size, size),
                at: (0.5, 0.5),
                image: emit.image,
                opacity: alpha,
                pose: None,
            });
        }
    }

    /// Whether the playhead is in an instrumental gap long enough for dots, and the
    /// theme has any.
    ///
    /// Blank lines are part of the gap: an LRC file marks one that way.
    fn interlude_gap(&self, time_ms: i64) -> bool {
        const GAP_MIN_MS: i64 = 1_200;
        if self.theme.interlude.is_none() {
            return false;
        }
        let lines = || self.lyrics.lines.iter().filter(|line| has_words(line));
        // A line that is still being sung is not a gap, even when the next line is
        // far away: without this the dots appear under every long line.
        if lines().any(|line| line.start_ms <= time_ms && time_ms < line.end_ms) {
            return false;
        }
        let Some(next) = lines().find(|line| line.start_ms > time_ms) else {
            return false;
        };
        let ended = lines().filter(|line| line.end_ms <= time_ms);
        let gap_start = ended.map(|line| line.end_ms).max().unwrap_or(time_ms);
        next.start_ms - gap_start >= GAP_MIN_MS
    }

    /// Draw the interlude dots, for a time that [`Self::interlude_gap`] is true for.
    ///
    /// `top` is where the dots go: under the last line when one is still on
    /// screen, else where a line would be. Returns where they end.
    fn push_interlude(&self, scene: &mut Scene, time_ms: i64, top: f32) -> f32 {
        let interlude = self.theme.interlude.unwrap_or_default();
        let dots = interlude.dots.clamp(1, 8);
        let size = (self.theme.font_px * 0.22).clamp(5.0, 48.0);
        let spread = size * 2.0;
        let total = spread * (dots as f32 - 1.0) + size;
        let centre = self.width as f32 * 0.5;
        let period = interlude.period_ms.max(120);
        let phase = (time_ms.rem_euclid(period as i64)) as f32 / period as f32;
        for index in 0..dots {
            // Each dot lags its neighbour, which is what makes three dots read as
            // a sweep rather than a blink.
            let offset = index as f32 * 0.18;
            let wave = ((phase - offset) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
            let alpha = 0.35 + 0.65 * wave;
            let x = centre - total * 0.5 + index as f32 * spread;
            scene.cmds.push(Cmd::Panel {
                rect: Rect::new(x, top, size, size),
                radius: size * 0.5,
                fill: self.theme.idle.with_alpha(self.theme.idle.a * alpha),
                border: Color::TRANSPARENT,
                border_px: 0.0,
            });
        }
        top + size
    }

    /// A single line explaining why there is nothing to show. Returns where it
    /// ends, which is `top` when there is nothing to say either.
    fn push_notice(&self, scene: &mut Scene, top: f32) -> f32 {
        let text = self.notice.unwrap_or_default();
        if text.is_empty() {
            return top;
        }
        let size = (self.theme.font_px * 0.6).max(12.0);
        let margin = self.theme.margin_px.max(0.0);
        let max_width = (self.width as f32 - margin * 2.0).max(1.0);
        self.push_plain(
            scene,
            PlainText {
                text,
                top,
                size,
                color: self.theme.idle,
                layer: Layer::Text,
                max_width,
                align: self.theme.align,
                alpha: 1.0,
            },
        );
        top + self.metrics.line_height_px(size)
    }

    /// Draw the readings above the animated line, centred over the run each
    /// one annotates.
    #[allow(clippy::too_many_arguments)]
    fn push_ruby(
        &self,
        scene: &mut Scene,
        line: &Line,
        advances: &[f32],
        x0: f32,
        top: f32,
        size: f32,
        alpha: f32,
    ) {
        let h = self.metrics.line_height_px(size);
        let colour = self.theme.translation;
        for ruby in &line.ruby {
            let start = ruby.start.min(advances.len());
            let end = (ruby.start + ruby.len).min(advances.len());
            if end <= start {
                continue;
            }
            let span: f32 = advances[start..end].iter().sum();
            let run_start: f32 = advances[..start].iter().sum();
            let reading: Vec<char> = ruby.reading.chars().collect();
            let radv: Vec<f32> = reading
                .iter()
                .map(|c| self.metrics.advance_px(*c, size))
                .collect();
            let width: f32 = radv.iter().sum();
            let mut x = x0 + run_start + (span - width) * 0.5;
            if width > span {
                x = x0 + run_start;
            }
            let colours = vec![colour; reading.len()];
            self.emit_text(
                scene,
                &ruby.reading,
                &radv,
                x,
                top,
                size,
                h,
                &colours,
                Layer::Translation,
                1.0,
                None,
                false,
                None,
                alpha,
            );
        }
    }

    fn push_plain(&self, scene: &mut Scene, plain: PlainText<'_>) {
        let PlainText {
            text,
            top,
            size,
            color,
            layer,
            max_width,
            align,
            alpha,
        } = plain;
        let h = self.metrics.line_height_px(size);
        let size = self.fitted_px(text, size, max_width);
        let advances: Vec<f32> = text
            .chars()
            .map(|c| self.metrics.advance_px(c, size))
            .collect();
        let total: f32 = advances.iter().sum();
        let x0 = self.start_x(total, max_width, align);
        let colors = vec![color; text.chars().count()];
        self.emit_text(
            scene, text, &advances, x0, top, size, h, &colors, layer, 0.5, None, false, None, alpha,
        );
    }

    /// Emit the shadow copies and then the glyph run.
    ///
    /// The halo is produced by drawing the same glyph at a ring of offsets, which
    /// is what keeps text readable over a bright desktop; a real blur would need
    /// a render target and buys little at these sizes.
    #[allow(clippy::too_many_arguments)]
    fn emit_text(
        &self,
        scene: &mut Scene,
        text: &str,
        advances: &[f32],
        x0: f32,
        top: f32,
        size: f32,
        h: f32,
        colors: &[Color],
        layer: Layer,
        shadow_strength: f32,
        wipe: Option<Wipe>,
        glow: bool,
        scales: Option<&[f32]>,
        alpha: f32,
    ) {
        let scale_at = |index: usize| scales.map(|values| values[index]).unwrap_or(1.0);
        // A scaled glyph keeps its baseline centred in the line box, so the big
        // character grows both ways instead of lifting off the text.
        let glyph_top = |index: usize| {
            let height = self.metrics.line_height_px(size * scale_at(index));
            top + (h - height) * 0.5
        };
        // A halo in the sung colour around what has been sung, drawn before the
        // shadow so the shadow sits over it. Eight copies at a wider radius read as a
        // glow at these sizes without a real blur pass.
        if glow && self.glow() > 0.0 {
            let colour = wipe.map(|w| w.sung).unwrap_or(self.theme.sung);
            let colour = colour.with_alpha(self.glow() * 0.25 * alpha);
            let radius = (size * 0.09).max(1.0);
            // Two rings fade the halo out instead of drawing one band; a real
            // blur pass would be cheaper and is the next step for this path.
            let rings = [
                (ring_offsets(radius * 2.0), 0.4),
                (ring_offsets(radius), 1.0),
            ];
            for (offsets, weight) in rings {
                let tint = colour.with_alpha(colour.a * weight);
                // It ends where the voice is. The words to come are often dim, and a
                // halo would be all that can be seen of them.
                let wipe = wipe.map(|wipe| Wipe { sung: tint, ..wipe });
                let color = match wipe {
                    Some(_) => tint.with_alpha(0.0),
                    None => tint,
                };
                for (ox, oy) in offsets {
                    let mut x = x0;
                    for (index, (ch, adv)) in text.chars().zip(advances).enumerate() {
                        let scale = scale_at(index);
                        let size = size * scale;
                        let height = self.metrics.line_height_px(size);
                        // Around a character that the emphasis made smaller, copies
                        // that far away would not melt into a halo.
                        let near = scale.min(1.0);
                        let top = glyph_top(index) + oy * near;
                        scene.cmds.push(Cmd::Glyph {
                            rect: Rect::new(x + ox * near, top, *adv, height),
                            ch,
                            color,
                            layer: Layer::Shadow,
                            size_px: size,
                            wipe,
                            stroke_px: 0.0,
                            gradient: None,
                            orientation: GlyphOrientation::Horizontal,
                        });
                        x += adv;
                    }
                }
            }
        }

        if let Some(shadow) = self.theme.shadow {
            let color = Color::rgba(
                shadow.color.r,
                shadow.color.g,
                shadow.color.b,
                shadow.color.a * shadow_strength * alpha,
            );
            for (ox, oy) in shadow_offsets(shadow) {
                let mut x = x0;
                for (index, (ch, adv)) in text.chars().zip(advances).enumerate() {
                    let glyph_size = size * scale_at(index);
                    let height = self.metrics.line_height_px(glyph_size);
                    scene.cmds.push(Cmd::Glyph {
                        rect: Rect::new(x + ox, glyph_top(index) + oy, *adv, height),
                        ch,
                        color,
                        layer: Layer::Shadow,
                        size_px: glyph_size,
                        wipe: None,
                        stroke_px: 0.0,
                        gradient: None,
                        orientation: GlyphOrientation::Horizontal,
                    });
                    x += adv;
                }
            }
        }

        if let Some(outline) = self.theme.outline {
            // The width goes with the size of the lyric. A translation or a reading
            // would drown in it.
            let share = (size / self.theme.font_px.max(1.0)).min(1.0);
            let width = outline.px.max(0.0) * share;
            if width > 0.0 && outline.color.a > 0.0 {
                let mut x = x0;
                for (index, (ch, adv)) in text.chars().zip(advances).enumerate() {
                    let glyph_size = size * scale_at(index);
                    let height = self.metrics.line_height_px(glyph_size);
                    scene.cmds.push(Cmd::Glyph {
                        rect: Rect::new(x, glyph_top(index), *adv, height),
                        ch,
                        color: outline.color.with_alpha(outline.color.a * alpha),
                        layer,
                        size_px: glyph_size,
                        wipe: None,
                        stroke_px: width,
                        gradient: None,
                        orientation: GlyphOrientation::Horizontal,
                    });
                    x += adv;
                }
            }
        }

        // A line-wide ramp: every glyph samples the same span, so the colour
        // runs continuously through the words rather than restarting at each.
        // It takes the place of the sung colour, so it fades with the line too.
        let gradient = self.theme.gradient.map(|(from, to)| Gradient {
            from: from.with_alpha(from.a * alpha),
            to: to.with_alpha(to.a * alpha),
            x0,
            x1: x0 + advances.iter().sum::<f32>(),
        });
        let mut x = x0;
        for (index, ((ch, adv), color)) in text.chars().zip(advances).zip(colors.iter()).enumerate()
        {
            let glyph_size = size * scale_at(index);
            let height = self.metrics.line_height_px(glyph_size);
            scene.cmds.push(Cmd::Glyph {
                rect: Rect::new(x, glyph_top(index), *adv, height),
                ch,
                color: color.with_alpha(color.a * alpha),
                layer,
                size_px: glyph_size,
                wipe: wipe.map(|wipe| Wipe {
                    sung: wipe.sung.with_alpha(wipe.sung.a * alpha),
                    ..wipe
                }),
                stroke_px: 0.0,
                gradient,
                orientation: GlyphOrientation::Horizontal,
            });
            x += adv;
        }
    }

    /// A duet line aligns to its singer's side; everything else follows the
    /// theme.
    fn align_for(&self, role: Role) -> Align {
        match role {
            Role::DuetLeft => Align::Left,
            Role::DuetRight => Align::Right,
            _ => self.theme.align,
        }
    }

    fn start_x(&self, total: f32, max_width: f32, align: Align) -> f32 {
        let inner = max_width.min(total.max(1.0));
        let left = (self.width as f32 - inner) * 0.5;
        match align {
            Align::Left => self.theme.margin_px,
            Align::Right => self.width as f32 - self.theme.margin_px - total,
            Align::Center => left + (inner - total) * 0.5,
        }
    }

    /// Colour each character of the active line.
    ///
    /// Syllabus-synced lines step per syllable; line-synced lines get a uniform
    /// wipe proportional to the elapsed fraction, which is what the browser
    /// overlay did with a CSS background clip.
    pub fn glyph_colors(&self, line: &Line, time_ms: i64) -> Vec<Color> {
        self.glyph_states(line, time_ms)
            .into_iter()
            .map(|state| Color::lerp(self.theme.unsung, self.theme.sung, state))
            .collect()
    }

    /// Progress of each character, `0.0` before its syllable starts and `1.0`
    /// once it ends.
    pub fn glyph_states(&self, line: &Line, time_ms: i64) -> Vec<f32> {
        let count = line.text.chars().count();
        let mut out = Vec::with_capacity(count);

        if line.is_syllable_synced() {
            for syl in &line.syllables {
                let state = if time_ms >= syl.end_ms() {
                    1.0
                } else if time_ms <= syl.start_ms {
                    0.0
                } else {
                    syl.progress_at(time_ms)
                };
                for _ in syl.text.chars() {
                    out.push(state);
                }
            }
            while out.len() < count {
                out.push(0.0);
            }
            out.truncate(count);
            return out;
        }

        let progress = line.progress_at(time_ms);
        let count_f = count.max(1) as f32;
        for i in 0..count {
            let span_start = i as f32 / count_f;
            let span_end = (i as f32 + 1.0) / count_f;
            out.push(((progress - span_start) / (span_end - span_start)).clamp(0.0, 1.0));
        }
        out
    }
}

/// Eight points on a ring, for every halo.
fn ring_offsets(radius: f32) -> Vec<(f32, f32)> {
    const RING: [(f32, f32); 8] = [
        (1.0, 0.0),
        (-1.0, 0.0),
        (0.0, 1.0),
        (0.0, -1.0),
        (0.707, 0.707),
        (-0.707, 0.707),
        (0.707, -0.707),
        (-0.707, -0.707),
    ];
    RING.iter().map(|(x, y)| (x * radius, y * radius)).collect()
}

/// Offsets for the shadow pass.
///
/// With no blur this is a single drop shadow. With a blur radius it becomes a
/// ring of eight copies, which reads as a soft outline.
pub fn shadow_offsets(shadow: Shadow) -> Vec<(f32, f32)> {
    if shadow.blur_px < 0.5 {
        return vec![(shadow.dx, shadow.dy)];
    }
    // Half the radius: eight copies at the full radius fuse into a solid blob
    // that swallows the glyph.
    ring_offsets(shadow.blur_px * 0.5)
        .into_iter()
        .map(|(x, y)| (shadow.dx + x, shadow.dy + y))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_one_glyph_per_character() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme::default();
        let scene = build_at(&lyrics, &theme, 1500);
        assert_eq!(scene.line_index, Some(0));
        // "hello world" + shadow, plus the idle next line + shadow.
        let text_glyphs = scene.glyphs_in(Layer::Text).len();
        assert!(text_glyphs >= "hello world".chars().count());
        assert!(scene.digest().contains("scene 1920x1080 t=1500 line=0"));
    }

    use lyra_model::{Line, Role, Syllable};

    fn lyrics_with_two_lines() -> Lyrics {
        let mut lyrics = Lyrics {
            lines: vec![
                Line::plain("hello world", 1000, 3000),
                Line::plain("second line", 3000, 5000),
            ],
            ..Lyrics::new()
        };
        lyrics.normalize();
        lyrics
    }

    fn build_at(lyrics: &Lyrics, theme: &Theme, t: i64) -> Scene {
        let metrics = ApproxMetrics::default();
        let builder = Builder::new(lyrics, theme, &metrics, 1920, 1080);
        let mut cursor = lyrics.cursor();
        builder.build(t, &mut cursor)
    }

    #[test]
    fn a_ramp_is_anchored_to_the_line() {
        let from = Color::rgb(1.0, 0.0, 0.0);
        let to = Color::rgb(0.0, 0.0, 1.0);
        let ramp = Gradient {
            from,
            to,
            x0: 100.0,
            x1: 300.0,
        };
        assert_eq!(ramp.at(100.0), from);
        assert_eq!(ramp.at(300.0), to);
        let middle = ramp.at(200.0);
        assert!((middle.r - 0.5).abs() < 0.01 && (middle.b - 0.5).abs() < 0.01);
        // Outside the span the ends hold, so a glyph poking past the line does
        // not wrap to the other colour.
        assert_eq!(ramp.at(0.0), from);
        assert_eq!(ramp.at(900.0), to);
    }

    #[test]
    fn a_gradient_theme_puts_a_ramp_on_every_glyph() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme {
            gradient: Some((Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0))),
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &theme, 1500);
        let ramps: Vec<Gradient> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    gradient: Some(gradient),
                    ..
                } => Some(*gradient),
                _ => None,
            })
            .collect();
        assert!(!ramps.is_empty(), "the fill glyphs carry a ramp");
        // One span for the whole line, not one per glyph.
        let first = ramps.first().unwrap();
        assert!(ramps.iter().all(|r| r.x0 == first.x0 && r.x1 == first.x1));
        assert!(first.x1 > first.x0);
    }
    #[test]
    fn a_romanisation_draws_under_the_translation() {
        let mut lyrics = Lyrics {
            lines: vec![{
                let mut line = Line::plain("hoshi", 0, 2000);
                line.translation = Some("Under the stars".into());
                line.romanization = Some("hoshi".into());
                line
            }],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let scene = build_at(&lyrics, &Theme::default(), 500);
        let translation: Vec<f32> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    layer: Layer::Translation,
                    rect,
                    ..
                } => Some(rect.y),
                _ => None,
            })
            .collect();
        assert!(
            !translation.is_empty(),
            "translation and romanisation drawn"
        );
        // Two rows: the translation and, lower down, the romanisation.
        let top = translation.iter().cloned().fold(f32::MAX, f32::min);
        let bottom = translation.iter().cloned().fold(0.0f32, f32::max);
        assert!(bottom > top, "the romanisation sits below the translation");
    }
    /// FNV-1a over the digest: the golden value for a field.
    fn golden_hash(scene: &Scene) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in scene.digest().as_bytes() {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }

    /// One golden digest per style field.
    ///
    /// The digest is backend-neutral: geometry, colours, the wipe, the ramp and
    /// the command order. It contains no font pixels, so it is stable across
    /// machines where a rendered image is not, and a change to any field's output
    /// fails a test named after it.
    #[test]
    fn golden_digests_per_style_field() {
        let lyrics = lyrics_with_two_lines();
        let base = Theme::default();
        let golden: [(&str, u64); 8] = [
            ("baseline", 0x2d37_8ff2_1c64_f88d),
            ("panel", 0xe3a9_71f2_b552_d2c0),
            ("stroke", 0x3093_4850_124e_f4c2),
            ("gradient", 0x6ad6_a8cb_23fe_551d),
            ("emphasis", 0xd7f6_8780_34b8_f6ea),
            ("transition", 0xfb9b_da92_bf99_9d98),
            ("interlude", 0x2dbe_9488_c932_a5f8),
            ("override", 0x0763_0952_5c06_4c9b),
        ];
        let cases: [(&str, Theme); 8] = [
            ("baseline", base.clone()),
            (
                "panel",
                Theme {
                    backdrop: Some(Color::rgba(0.05, 0.06, 0.1, 0.94)),
                    panel_radius: 28.0,
                    panel_border: Some(Color::rgb(0.9, 0.8, 0.6)),
                    panel_border_px: 2.0,
                    ..base.clone()
                },
            ),
            (
                "stroke",
                Theme {
                    outline: Some(Outline {
                        px: 2.0,
                        color: Color::rgb(1.0, 0.96, 0.9),
                    }),
                    ..base.clone()
                },
            ),
            (
                "gradient",
                Theme {
                    gradient: Some((Color::rgb(1.0, 0.1, 0.2), Color::rgb(0.2, 0.4, 1.0))),
                    ..base.clone()
                },
            ),
            (
                "emphasis",
                Theme {
                    emphasis: Some(Emphasis {
                        scale: 2.0,
                        neighbour_scale: 0.55,
                        neighbour_opacity: 0.35,
                    }),
                    ..base.clone()
                },
            ),
            (
                "transition",
                Theme {
                    transition: Some(Transition {
                        fade_ms: 400,
                        slide_px: 20.0,
                        out_ms: 240,
                    }),
                    ..base.clone()
                },
            ),
            (
                "interlude",
                Theme {
                    interlude: Some(Interlude {
                        dots: 3,
                        period_ms: 900,
                    }),
                    ..base.clone()
                },
            ),
            (
                "override",
                Theme {
                    line_styles: vec![LineStyle {
                        line: 0,
                        sung: Some(Color::rgb(1.0, 0.34, 0.42)),
                        unsung: Some(Color::rgb(0.97, 0.94, 0.88)),
                        font_px: Some(72.0),
                    }],
                    ..base.clone()
                },
            ),
        ];
        // The emphasis needs per-syllable timing and the interlude needs a gap; a
        // plain line exercises neither and their digests would match the baseline.
        let mut syllable_lyrics = Lyrics {
            lines: vec![Line::from_syllables(
                vec![
                    Syllable::new("hello ", 1000, 500),
                    Syllable::new("world", 1500, 1500),
                ],
                Role::Lead,
            )],
            ..Lyrics::new()
        };
        syllable_lyrics.normalize();
        let mut gap_lyrics = Lyrics {
            lines: vec![
                Line::from_syllables(vec![Syllable::new("one", 0, 800)], Role::Lead),
                Line::from_syllables(vec![Syllable::new("two", 9000, 800)], Role::Lead),
            ],
            ..Lyrics::new()
        };
        gap_lyrics.normalize();

        let at = 1_200;
        for (name, theme) in cases {
            let hash = match name {
                "emphasis" => golden_hash(&build_at(&syllable_lyrics, &theme, at)),
                "interlude" => golden_hash(&build_at(&gap_lyrics, &theme, 3000)),
                _ => golden_hash(&build_at(&lyrics, &theme, at)),
            };
            let expected = golden
                .iter()
                .find(|(field, _)| *field == name)
                .map(|(_, hash)| *hash)
                .expect("a pinned digest for every field");
            println!("GOLDEN {name} {hash:#018x}");
            if expected != 0 {
                assert_eq!(hash, expected, "golden digest changed for {name}");
            }
        }
    }
    #[test]
    fn a_line_override_changes_one_line_only() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme {
            line_styles: vec![LineStyle {
                line: 0,
                sung: Some(Color::rgb(1.0, 0.0, 0.0)),
                unsung: Some(Color::rgb(0.0, 1.0, 0.0)),
                font_px: Some(96.0),
            }],
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &theme, 1_500);
        let sizes: Vec<f32> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    layer: Layer::Text,
                    size_px,
                    ..
                } => Some(*size_px),
                _ => None,
            })
            .collect();
        assert!(
            sizes.iter().any(|size| (*size - 96.0).abs() < 0.01),
            "the overridden line is larger: {sizes:?}"
        );
        assert!(
            sizes.iter().any(|size| (*size - 56.0).abs() < 0.01),
            "the next line keeps the theme size: {sizes:?}"
        );
        // A line without an override uses the theme colours.
        let plain = build_at(&lyrics, &Theme::default(), 1_500);
        let reds = |scene: &Scene| {
            scene
                .cmds
                .iter()
                .filter(|cmd| {
                    matches!(
                        cmd,
                        Cmd::Glyph {
                            layer: Layer::Text,
                            ..
                        }
                    )
                })
                .count()
        };
        assert!(reds(&scene) > 0 && reds(&plain) > 0);
    }
    #[test]
    fn a_line_fades_out_after_it_ends() {
        let mut lyrics = Lyrics {
            lines: vec![
                Line::from_syllables(vec![Syllable::new("one", 0, 1000)], Role::Lead),
                Line::from_syllables(vec![Syllable::new("two", 6000, 1000)], Role::Lead),
            ],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let theme = Theme {
            transition: Some(Transition {
                fade_ms: 0,
                slide_px: 0.0,
                out_ms: 400,
            }),
            ..Theme::default()
        };
        let alpha = |scene: &Scene| -> f32 {
            scene
                .cmds
                .iter()
                .find_map(|cmd| match cmd {
                    Cmd::Glyph {
                        layer: Layer::Text,
                        color,
                        ..
                    } => Some(color.a),
                    _ => None,
                })
                .unwrap_or(0.0)
        };
        // Still inside the line: full strength.
        assert!(alpha(&build_at(&lyrics, &theme, 800)) > 0.9);
        // 200 ms after it ended the line is half gone.
        let fading = alpha(&build_at(&lyrics, &theme, 1200));
        assert!((0.3..0.7).contains(&fading), "half faded, saw {fading}");
        // 400 ms after it ended it is invisible, which is what retires it.
        assert!(alpha(&build_at(&lyrics, &theme, 1500)) < 0.01);
    }
    #[test]
    fn a_line_fades_in_and_slides_up() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme {
            transition: Some(Transition {
                fade_ms: 400,
                slide_px: 20.0,
                out_ms: 0,
            }),
            ..Theme::default()
        };
        // "hello world" starts at 1000 ms.
        let at_start = build_at(&lyrics, &theme, 1_000);
        let mid = build_at(&lyrics, &theme, 1_200);
        let settled = build_at(&lyrics, &theme, 1_500);

        let first_alpha = |scene: &Scene| -> f32 {
            scene
                .cmds
                .iter()
                .find_map(|cmd| match cmd {
                    Cmd::Glyph {
                        layer: Layer::Text,
                        color,
                        ..
                    } => Some(color.a),
                    _ => None,
                })
                .unwrap_or(1.0)
        };
        let first_top = |scene: &Scene| -> f32 {
            scene
                .cmds
                .iter()
                .find_map(|cmd| match cmd {
                    Cmd::Glyph {
                        layer: Layer::Text,
                        rect,
                        ..
                    } => Some(rect.y),
                    _ => None,
                })
                .unwrap_or(0.0)
        };
        assert!(first_alpha(&at_start) < 0.05, "the line starts faint");
        assert!(first_alpha(&mid) > first_alpha(&at_start));
        assert!(first_alpha(&settled) > 0.99, "settled at full strength");
        assert!(
            first_top(&at_start) > first_top(&settled),
            "the slide starts lower and rises: {} then {}",
            first_top(&at_start),
            first_top(&settled)
        );
        // Without a transition the first frame is already at full strength.
        let plain = build_at(&lyrics, &Theme::default(), 1_000);
        assert!(first_alpha(&plain) > 0.99);
    }
    #[test]
    fn a_line_throws_sparks_that_fade_with_age() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme {
            emit: Some(Emit {
                image: 0,
                count: 24,
                ..Emit::default()
            }),
            ..Theme::default()
        };
        let spark_count = |scene: &Scene| {
            scene
                .cmds
                .iter()
                .filter(|cmd| matches!(cmd, Cmd::Sprite { .. }))
                .count()
        };
        // "hello world" starts at 1000 ms.
        let early = spark_count(&build_at(&lyrics, &theme, 1_050));
        let later = spark_count(&build_at(&lyrics, &theme, 1_600));
        assert!(early > 0, "sparks right after the line starts");
        assert!(
            later <= early,
            "the burst thins as particles expire: {early} then {later}"
        );
        assert_eq!(spark_count(&build_at(&lyrics, &theme, 6_000)), 0);
        // Determinism: the same time gives the same picture.
        assert_eq!(
            build_at(&lyrics, &theme, 1_050).digest(),
            build_at(&lyrics, &theme, 1_050).digest()
        );
        assert_eq!(spark_count(&build_at(&lyrics, &Theme::default(), 1_050)), 0);
    }

    #[test]
    fn a_gap_gets_dots_and_a_short_gap_does_not() {
        let mut lyrics = Lyrics {
            lines: vec![
                Line::from_syllables(vec![Syllable::new("one", 0, 1500)], Role::Lead),
                Line::from_syllables(vec![Syllable::new("two", 9000, 1500)], Role::Lead),
            ],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let theme = Theme {
            interlude: Some(Interlude {
                dots: 3,
                period_ms: 600,
            }),
            ..Theme::default()
        };
        // 3000 ms sits in the 1.5 s..9 s gap, so three dots appear.
        let scene = build_at(&lyrics, &theme, 3000);
        let dots = scene
            .cmds
            .iter()
            .filter(|cmd| matches!(cmd, Cmd::Panel { .. }))
            .count();
        assert_eq!(dots, 3, "three dots in the gap");

        // The same theme without the interlude draws nothing at all, which is
        // what the overlay did before the feature existed.
        let plain = build_at(&lyrics, &Theme::default(), 3000);
        assert!(!plain
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Panel { .. })));

        // A line that is still being sung is not a gap, even when the next line
        // is far away; without this the dots appear under every long line.
        let mut long = Lyrics {
            lines: vec![
                Line::from_syllables(vec![Syllable::new("one", 0, 8000)], Role::Lead),
                Line::from_syllables(vec![Syllable::new("two", 20000, 1500)], Role::Lead),
            ],
            ..Lyrics::new()
        };
        long.normalize();
        let scene = build_at(&long, &theme, 3000);
        assert!(
            !scene
                .cmds
                .iter()
                .any(|cmd| matches!(cmd, Cmd::Panel { .. })),
            "no dots while a line is singing"
        );

        // A line that ends just before the next one is not a gap worth dots.
        let mut tight = Lyrics {
            lines: vec![
                Line::from_syllables(vec![Syllable::new("one", 0, 1500)], Role::Lead),
                Line::from_syllables(vec![Syllable::new("two", 2200, 1500)], Role::Lead),
            ],
            ..Lyrics::new()
        };
        tight.normalize();
        let scene = build_at(&tight, &theme, 1800);
        assert!(!scene
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Panel { .. })));

        // The gap starts where the last line ended, however long ago the first did.
        let later = Lyrics {
            lines: vec![
                Line::plain("one", 0, 1_500),
                Line::plain("two", 2_000, 9_000),
                Line::plain("three", 9_800, 12_000),
            ],
            ..Lyrics::new()
        };
        let scene = build_at(&later, &theme, 9_400);
        assert!(!scene
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Panel { .. })));
    }

    #[test]
    fn a_blank_line_is_a_gap_like_any_other() {
        // An LRC file has no line ends. A timestamp without words says that the
        // line before is over, and takes up the time until the next one.
        let lyrics = |next: i64| {
            let mut lyrics = Lyrics::new();
            for (text, start, end) in [
                ("", 0, 3_000),
                ("one", 3_000, 5_000),
                (" ", 5_000, next),
                ("two", next, next + 2_000),
                ("", next + 2_000, next + 9_000),
            ] {
                lyrics.lines.push(Line::plain(text, start, end));
            }
            lyrics
        };
        let theme = Theme {
            interlude: Some(Interlude::default()),
            lines_ahead: 1,
            ..Theme::default()
        };
        let dots_at = |lyrics: &Lyrics, theme: &Theme, time_ms: i64| -> Vec<f32> {
            let scene = build_at(lyrics, theme, time_ms);
            let dots = scene.cmds.iter().filter_map(|cmd| match cmd {
                Cmd::Panel { rect, .. } => Some(rect.y),
                _ => None,
            });
            let dots: Vec<f32> = dots.collect();
            // The dots stand for the next line, so it is either them or the words.
            assert_eq!(dots.is_empty(), scene.glyph_count() > 0, "{time_ms} ms");
            dots
        };

        let long = lyrics(15_000);
        // Before the first words and between two lines alike, in the same place.
        let before = dots_at(&long, &theme, 500);
        assert_eq!(before.len(), 3);
        assert_eq!(dots_at(&long, &theme, 9_000), before);
        assert_eq!(dots_at(&long, &theme, 14_999), before);
        assert_eq!(build_at(&long, &theme, 9_000).line_index, Some(2));
        // While there are words, shortly before the first ones, and without a wish
        // for dots there are none.
        for time_ms in [2_500, 4_000, 15_000] {
            assert!(dots_at(&long, &theme, time_ms).is_empty(), "{time_ms} ms");
        }
        assert!(dots_at(&long, &Theme::default(), 9_000).is_empty());
        // Too short for dots. After the last words nothing follows at all.
        assert!(dots_at(&lyrics(6_000), &theme, 5_500).is_empty());
        let after = build_at(&long, &theme, 18_000);
        assert!(after
            .cmds
            .iter()
            .all(|cmd| !matches!(cmd, Cmd::Panel { .. })));
    }
    #[test]
    fn the_emphasis_grows_one_character_and_fades_the_rest() {
        let mut lyrics = Lyrics {
            lines: vec![Line::from_syllables(
                vec![Syllable::new("He", 0, 500), Syllable::new("llo", 500, 500)],
                Role::Lead,
            )],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let theme = Theme {
            emphasis: Some(Emphasis {
                scale: 2.0,
                neighbour_scale: 0.5,
                neighbour_opacity: 0.4,
            }),
            ..Theme::default()
        };
        // Inside the first syllable: "H" is the focus, "ello" the neighbours.
        let scene = build_at(&lyrics, &theme, 200);
        let sizes: Vec<f32> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    layer: Layer::Text,
                    size_px,
                    ..
                } => Some(*size_px),
                _ => None,
            })
            .collect();
        let largest = sizes.iter().cloned().fold(0.0f32, f32::max);
        let smallest = sizes.iter().cloned().fold(f32::MAX, f32::min);
        assert!(
            largest >= smallest * 3.5,
            "one glyph at twice the size, the rest at half: {smallest}..{largest}"
        );
        // The neighbours are faded relative to a line without emphasis; the
        // focus keeps the colour it was given.
        let plain = build_at(&lyrics, &Theme::default(), 200);
        let alphas = |scene: &Scene| -> (f32, f32) {
            let values: Vec<f32> = scene
                .cmds
                .iter()
                .filter_map(|cmd| match cmd {
                    Cmd::Glyph {
                        layer: Layer::Text,
                        color,
                        ..
                    } => Some(color.a),
                    _ => None,
                })
                .collect();
            (
                values.iter().cloned().fold(f32::MAX, f32::min),
                values.iter().cloned().fold(0.0, f32::max),
            )
        };
        let (dim, bright) = alphas(&scene);
        let (plain_dim, plain_bright) = alphas(&plain);
        assert!(
            dim < plain_dim,
            "the neighbours fade: {dim} against {plain_dim}"
        );
        assert!(
            (bright - plain_bright).abs() < f32::EPSILON,
            "the focus keeps its colour: {bright} against {plain_bright}"
        );
    }
    /// The character that is larger than the others, when there is one.
    fn focus_at(lyrics: &Lyrics, time_ms: i64) -> Option<char> {
        let theme = Theme {
            emphasis: Some(Emphasis::default()),
            lines_ahead: 0,
            ..Theme::default()
        };
        let scene = build_at(lyrics, &theme, time_ms);
        let sizes: Vec<(char, f32)> = scene
            .glyphs_in(Layer::Text)
            .into_iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph { ch, size_px, .. } => Some((*ch, *size_px)),
                _ => None,
            })
            .collect();
        let smallest = sizes.iter().map(|(_, size)| *size).fold(f32::MAX, f32::min);
        let large: Vec<char> = sizes
            .iter()
            .filter(|(_, size)| *size > smallest * 2.0)
            .map(|(ch, _)| *ch)
            .collect();
        assert!(large.len() <= 1, "one focus at most: {large:?}");
        large.first().copied()
    }

    #[test]
    fn the_emphasis_rests_in_the_gaps_between_syllables() {
        let mut line = Line::from_syllables(
            vec![
                Syllable::new("ab ", 1_000, 300),
                Syllable::new("cd ", 1_500, 300),
                Syllable::new("ef", 2_000, 300),
            ],
            Role::Lead,
        );
        // TTML times a line and its words separately, so a line can be on
        // screen before its first word and after its last one.
        line.start_ms = 500;
        line.end_ms = 4_000;
        let lyrics = Lyrics {
            lines: vec![line],
            ..Lyrics::new()
        };
        for (time_ms, focus) in [
            (500, 'a'),
            (999, 'a'),
            (1_100, 'a'),
            (1_300, 'a'),
            (1_499, 'a'),
            (1_500, 'c'),
            (1_900, 'c'),
            (2_100, 'e'),
            (2_300, 'e'),
            (3_999, 'e'),
            (60_000, 'e'),
        ] {
            assert_eq!(focus_at(&lyrics, time_ms), Some(focus), "at {time_ms} ms");
        }
        // Without word timing there is nothing to follow, so nothing shrinks.
        let plain = lyrics_with_two_lines();
        assert_eq!(focus_at(&plain, 1_500), None);
        let theme = Theme {
            emphasis: Some(Emphasis::default()),
            ..Theme::default()
        };
        assert_eq!(
            build_at(&plain, &theme, 1_500).digest(),
            build_at(&plain, &Theme::default(), 1_500).digest()
        );
    }

    #[test]
    fn the_emphasis_skips_spaces() {
        // Enhanced LRC writes the space before its word, and some sources give
        // a space a time of its own.
        let lyrics = Lyrics {
            lines: vec![Line::from_syllables(
                vec![
                    Syllable::new(" ", 1_000, 100),
                    Syllable::new("ab", 1_100, 400),
                    Syllable::new(" cd", 1_500, 500),
                    Syllable::new(" ", 2_000, 500),
                    Syllable::new("ef", 2_500, 500),
                ],
                Role::Lead,
            )],
            ..Lyrics::new()
        };
        for (time_ms, focus) in [
            (1_050, 'a'),
            (1_200, 'a'),
            (1_600, 'c'),
            (2_100, 'c'),
            (2_600, 'e'),
        ] {
            assert_eq!(focus_at(&lyrics, time_ms), Some(focus), "at {time_ms} ms");
        }
    }

    #[test]
    fn a_gradient_fades_in_with_its_line() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme {
            gradient: Some((
                Color::rgba(1.0, 0.0, 0.0, 0.8),
                Color::rgba(0.0, 0.0, 1.0, 0.4),
            )),
            transition: Some(Transition {
                fade_ms: 400,
                slide_px: 0.0,
                out_ms: 200,
            }),
            lines_ahead: 0,
            ..Theme::default()
        };
        let ramp_at = |time_ms: i64| {
            let scene = build_at(&lyrics, &theme, time_ms);
            let ramp = scene.cmds.iter().find_map(|cmd| match cmd {
                Cmd::Glyph { gradient, .. } => *gradient,
                _ => None,
            });
            let ramp = ramp.expect("the fill carries a ramp");
            (ramp.from.a, ramp.to.a)
        };
        let close = |(from, to): (f32, f32), share: f32| {
            assert!((from - 0.8 * share).abs() < 1e-4, "{from} at {share}");
            assert!((to - 0.4 * share).abs() < 1e-4, "{to} at {share}");
        };
        // The second line starts at 3000 and ends at 5000.
        close(ramp_at(3_000), 0.0);
        close(ramp_at(3_100), 0.25);
        close(ramp_at(3_400), 1.0);
        close(ramp_at(5_000), 1.0);
        close(ramp_at(5_150), 0.25);
    }

    #[test]
    fn another_text_size_keeps_the_proportions() {
        let mut theme = Theme {
            font_px: 40.0,
            translation_px: 20.0,
            romanization_px: 10.0,
            line_styles: vec![
                LineStyle {
                    line: 1,
                    sung: None,
                    unsung: None,
                    font_px: Some(50.0),
                },
                LineStyle {
                    line: 2,
                    sung: Some(Color::WHITE),
                    unsung: None,
                    font_px: None,
                },
            ],
            ..Theme::default()
        };
        theme.resize_text(120.0);
        assert_eq!(theme.font_px, 120.0);
        assert_eq!(theme.translation_px, 60.0);
        assert_eq!(theme.romanization_px, 30.0);
        assert_eq!(theme.line_styles[0].font_px, Some(150.0));
        assert_eq!(theme.line_styles[1].font_px, None);
        // A theme without a text size has no proportions to keep.
        theme.font_px = 0.0;
        theme.resize_text(50.0);
        assert_eq!((theme.font_px, theme.translation_px), (50.0, 60.0));
    }

    #[test]
    fn a_translation_of_size_zero_takes_no_room() {
        let mut line = Line::plain("text", 0, 2_000);
        line.translation = Some("translation".into());
        line.romanization = Some("romanisation".into());
        let mut lyrics = Lyrics {
            lines: vec![line],
            ..Lyrics::new()
        };
        let theme = Theme {
            translation_px: 0.0,
            romanization_px: 0.0,
            ..Theme::default()
        };
        let hidden = build_at(&lyrics, &theme, 1_000);
        lyrics.lines[0].translation = None;
        lyrics.lines[0].romanization = None;
        assert_eq!(hidden, build_at(&lyrics, &theme, 1_000));
    }

    /// A line with everything that can belong to one.
    fn full_line() -> Line {
        let mut line = Line::from_syllables(vec![Syllable::new("漢字", 1_000, 1_000)], Role::Lead);
        line.translation = Some("t".into());
        line.romanization = Some("r".into());
        line.ruby.push(lyra_model::Ruby {
            start: 0,
            len: 2,
            reading: "か".into(),
        });
        line
    }

    /// Every glyph that is drawn: the character, its pass, its strength and its
    /// height on the frame. The sung colour has to fade like the rest.
    fn glyph_alphas(scene: &Scene) -> Vec<(char, Layer, f32, f32)> {
        scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    rect,
                    ch,
                    color,
                    layer,
                    wipe,
                    ..
                } => {
                    let sung = wipe.map_or(color.a, |wipe| wipe.sung.a);
                    Some((*ch, *layer, color.a.max(sung), rect.y))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn what_belongs_to_a_line_comes_and_goes_with_it() {
        let lyrics = Lyrics {
            lines: vec![full_line()],
            ..Lyrics::new()
        };
        let theme = Theme {
            glow: 0.5,
            outline: Some(Outline::default()),
            transition: Some(Transition {
                fade_ms: 400,
                slide_px: 20.0,
                out_ms: 200,
            }),
            ..Theme::default()
        };
        let there = glyph_alphas(&build_at(&lyrics, &theme, 1_500));
        // Reading, line, translation and romanisation.
        for ch in ['か', '漢', 't', 'r'] {
            assert!(there.iter().any(|(drawn, ..)| *drawn == ch), "{ch}");
        }
        // The line runs from 1000 to 2000.
        for (time_ms, share, below) in [
            (1_000, 0.0, 20.0),
            (1_100, 0.25, 15.0),
            (1_300, 0.75, 5.0),
            (1_400, 1.0, 0.0),
            (2_000, 1.0, 0.0),
            (2_050, 0.75, 0.0),
            (2_200, 0.0, 0.0),
            (9_000, 0.0, 0.0),
        ] {
            let now = glyph_alphas(&build_at(&lyrics, &theme, time_ms));
            assert_eq!(now.len(), there.len(), "at {time_ms} ms");
            for (now, there) in now.iter().zip(&there) {
                let (ch, layer, alpha, y) = *now;
                let what = format!("{ch} in {layer:?} at {time_ms} ms");
                assert!((alpha - there.2 * share).abs() < 1e-4, "{what}: {alpha}");
                assert!((y - there.3 - below).abs() < 0.01, "{what}: {y}");
            }
        }
    }

    #[test]
    fn a_backing_vocal_is_dim_and_stays_with_the_theme() {
        let scene_of = |role: Role, transition: Option<Transition>| {
            let mut line = full_line();
            line.role = role;
            let lyrics = Lyrics {
                lines: vec![line],
                ..Lyrics::new()
            };
            let theme = Theme {
                glow: 0.5,
                transition,
                ..Theme::default()
            };
            build_at(&lyrics, &theme, 1_500)
        };
        let lead = glyph_alphas(&scene_of(Role::Lead, None));
        let backing = glyph_alphas(&scene_of(Role::Background, None));
        assert_eq!(lead.len(), backing.len());
        for (lead, backing) in lead.iter().zip(&backing) {
            assert!(lead.2 > 0.0);
            let share = backing.2 / lead.2;
            assert!((share - BACKING_STRENGTH).abs() < 1e-4, "{backing:?}");
            assert_eq!(lead.3, backing.3, "the same place");
        }
        // It fades in from nothing like any other line.
        let half = Some(Transition {
            fade_ms: 1_000,
            slide_px: 0.0,
            out_ms: 0,
        });
        let fading = glyph_alphas(&scene_of(Role::Background, half));
        for (fading, backing) in fading.iter().zip(&backing) {
            assert!((fading.2 - backing.2 * 0.5).abs() < 1e-4, "{fading:?}");
        }
        // Centred, where the lines of a duet take a side each.
        let left_edge = |role: Role| match &scene_of(role, None).cmds[1] {
            Cmd::Glyph { rect, .. } => rect.x,
            other => panic!("expected a glyph, got {other:?}"),
        };
        assert_eq!(left_edge(Role::Background), left_edge(Role::Lead));
        assert!(left_edge(Role::DuetLeft) < left_edge(Role::Lead));
    }

    /// The copies of a halo stand apart where they are too far from a small character.
    #[test]
    fn the_halo_is_smaller_around_a_smaller_character() {
        let mut lyrics = Lyrics {
            lines: vec![Line::from_syllables(
                vec![Syllable::new("He", 0, 500)],
                Role::Lead,
            )],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let theme = Theme {
            glow: 1.0,
            shadow: None,
            emphasis: Some(Emphasis {
                scale: 2.0,
                neighbour_scale: 0.5,
                neighbour_opacity: 1.0,
            }),
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &theme, 200);
        // How far the copies of a character are from it, to the side and up or down.
        let reach = |wanted: char| {
            let places = |of: Layer| {
                let cmds = scene.cmds.iter().filter_map(move |cmd| match cmd {
                    Cmd::Glyph {
                        rect, ch, layer, ..
                    } if *ch == wanted && *layer == of => Some((rect.x, rect.y)),
                    _ => None,
                });
                cmds.collect::<Vec<_>>()
            };
            let (x, y) = places(Layer::Text)[0];
            let copies = places(Layer::Shadow);
            assert_eq!(copies.len(), 16);
            copies.iter().fold((0.0f32, 0.0f32), |most, copy| {
                (
                    most.0.max((copy.0 - x).abs()),
                    most.1.max((copy.1 - y).abs()),
                )
            })
        };
        let usual = theme.font_px * 0.18;
        for (ch, expected) in [('H', usual), ('e', usual * 0.5)] {
            let (aside, above) = reach(ch);
            assert!((aside - expected).abs() < 0.01, "{ch}: {aside}");
            assert!((above - expected).abs() < 0.01, "{ch}: {above}");
        }
    }

    #[test]
    fn the_enlarged_character_touches_nothing() {
        let lyrics = Lyrics {
            lines: vec![full_line(), Line::plain("x", 5_000, 6_000)],
            ..Lyrics::new()
        };
        let boxes = |scale: f32, center_vertically: bool| {
            let theme = Theme {
                shadow: None,
                center_vertically,
                emphasis: Some(Emphasis {
                    scale,
                    ..Emphasis::default()
                }),
                ..Theme::default()
            };
            let scene = build_at(&lyrics, &theme, 1_500);
            move |wanted: char| {
                let found = scene.cmds.iter().find_map(|cmd| match cmd {
                    Cmd::Glyph { rect, ch, .. } if *ch == wanted => Some(*rect),
                    _ => None,
                });
                found.unwrap_or_else(|| panic!("{wanted} is drawn"))
            }
        };
        for scale in [0.5f32, 1.0, 1.35, 2.0, 4.0] {
            let box_of = boxes(scale, false);
            let (reading, focus, translation) = (box_of('か'), box_of('漢'), box_of('t'));
            assert!(reading.bottom() <= focus.y + 0.01, "above, at {scale}");
            assert!(focus.bottom() <= translation.y + 0.01, "below, at {scale}");
            // It takes exactly the room it needs: what it reaches over the line on
            // both sides. A focus that is no larger than the line needs none.
            let usual = boxes(1.0, false);
            let larger = (focus.h - usual('漢').h).max(0.0);
            let moved = translation.y - usual('t').y;
            assert!((moved - larger).abs() < 0.01, "{moved} at {scale}");
        }

        // The room is the same on both sides, so a line on its own stays centred.
        let alone = Lyrics {
            lines: vec![Line::from_syllables(
                vec![Syllable::new("漢字", 1_000, 1_000)],
                Role::Lead,
            )],
            ..Lyrics::new()
        };
        for scale in [1.0f32, 2.0] {
            let theme = Theme {
                shadow: None,
                center_vertically: true,
                emphasis: Some(Emphasis {
                    scale,
                    ..Emphasis::default()
                }),
                ..Theme::default()
            };
            let (top, bottom) = text_bounds(&build_at(&alone, &theme, 1_500));
            let middle = (top + bottom) * 0.5;
            assert!((middle - 540.0).abs() <= 1.0, "{middle} at {scale}");
        }
    }

    #[test]
    fn a_line_of_its_own_size_gets_the_room_it_needs() {
        let mut line = Line::from_syllables(vec![Syllable::new("漢字", 0, 2_000)], Role::Lead);
        line.translation = Some("translation".into());
        line.ruby.push(lyra_model::Ruby {
            start: 0,
            len: 2,
            reading: "かんじ".into(),
        });
        let lyrics = Lyrics {
            lines: vec![line, Line::plain("next", 2_000, 4_000)],
            ..Lyrics::new()
        };
        let metrics = ApproxMetrics::default();
        for size in [28.0f32, 56.0, 112.0] {
            let theme = Theme {
                shadow: None,
                line_styles: vec![LineStyle {
                    line: 0,
                    sung: None,
                    unsung: None,
                    font_px: Some(size),
                }],
                decorations: vec![Decoration {
                    place: PlaceBox::Line,
                    at: (0.0, 1.0),
                    size_px: (10.0, 0.0),
                    ..Decoration::default()
                }],
                ..Theme::default()
            };
            let scene = build_at(&lyrics, &theme, 1_000);
            let box_of = |wanted: char| {
                scene
                    .cmds
                    .iter()
                    .find_map(|cmd| match cmd {
                        Cmd::Glyph {
                            rect, ch, size_px, ..
                        } if *ch == wanted => Some((*rect, *size_px)),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{wanted} is drawn"))
            };
            let near = |a: f32, b: f32, what: &str| {
                assert!((a - b).abs() < 0.01, "{what} at {size} px: {a} against {b}");
            };
            let (reading, reading_px) = box_of('か');
            let (text, text_px) = box_of('漢');
            let (translation, translation_px) = box_of('t');
            let (next, next_px) = box_of('x');
            near(text_px, size, "the line");
            near(reading_px, size * 0.5, "its reading");
            // Everything under the line starts where the line's own box ends.
            near(
                text.y,
                reading.bottom() + theme.line_gap_px * 0.1,
                "the line's top",
            );
            near(text.h, metrics.line_height_px(size), "the line's height");
            near(
                translation.y,
                text.bottom() + theme.line_gap_px * 0.35,
                "the translation's top",
            );
            near(translation_px, theme.translation_px, "the translation");
            // The preview keeps the theme's size: only the sung line differs.
            near(next_px, theme.font_px, "the next line");
            near(
                next.y,
                translation.bottom() + theme.line_gap_px,
                "the next line's top",
            );
            let sprite = scene.cmds.iter().find_map(|cmd| match cmd {
                Cmd::Sprite { rect, .. } => Some(*rect),
                _ => None,
            });
            near(
                sprite.expect("the decoration is placed").y,
                text.bottom(),
                "the bottom of the line box",
            );
        }
    }

    #[test]
    fn a_line_of_an_impossible_size_gets_the_nearest_one() {
        let lyrics = Lyrics {
            lines: vec![Line::plain("x", 0, 2_000)],
            ..Lyrics::new()
        };
        for (asked, drawn) in [(-5.0, 8.0), (1.0, 8.0), (9.0, 9.0), (1e6, 400.0)] {
            let theme = Theme {
                line_styles: vec![LineStyle {
                    line: 0,
                    sung: None,
                    unsung: None,
                    font_px: Some(asked),
                }],
                ..Theme::default()
            };
            let scene = build_at(&lyrics, &theme, 1_000);
            let sizes = scene.cmds.iter().filter_map(|cmd| match cmd {
                Cmd::Glyph { size_px, .. } => Some(*size_px),
                _ => None,
            });
            assert!(sizes.clone().count() > 0);
            assert!(sizes.clone().all(|size| size == drawn), "{asked} px");
        }
    }

    #[test]
    fn an_outline_adds_one_dilated_glyph_per_character() {
        let lyrics = lyrics_with_two_lines();
        let plain = build_at(&lyrics, &Theme::default(), 1500);
        let stroked = build_at(
            &lyrics,
            &Theme {
                outline: Some(Outline {
                    px: 2.0,
                    color: Color::rgb(1.0, 1.0, 1.0),
                }),
                ..Theme::default()
            },
            1500,
        );
        let count = |scene: &Scene| {
            scene
                .cmds
                .iter()
                .filter(|c| matches!(c, Cmd::Glyph { .. }))
                .count()
        };
        let extra = count(&stroked) - count(&plain);
        // The renderer dilates the cached mask, so each character costs one
        // dilated blit.
        assert!(
            extra > 0 && extra < 64,
            "one stroke glyph per character, saw {extra}"
        );
        assert!(
            stroked.cmds.iter().any(|c| matches!(
                c,
                Cmd::Glyph { color, stroke_px, .. }
                    if *color == Color::rgb(1.0, 1.0, 1.0) && *stroke_px > 0.0
            )),
            "the stroke reaches the scene with a width"
        );
    }
    #[test]
    fn motion_uses_song_time_and_only_its_selected_band() {
        let motion = Motion {
            pivot: (0.5, 0.0),
            spin_rpm: 30.0,
            swing_deg: 5.0,
            float_px: 10.0,
            pulse: 0.05,
            period_ms: 2000,
            band: Some(AudioBand::Bass),
            audio_scale: 0.2,
            audio_brightness: 0.4,
        };
        let silent = AudioLevels::default();
        let (rise, pose) = motion.sample(500, silent);
        assert!((rise - 10.0).abs() < 0.001);
        assert!((pose.radians.to_degrees() - 95.0).abs() < 0.001);
        assert_eq!(pose.scale, 1.05);
        assert_eq!(motion.sample(2500, silent), (rise, pose));
        let (_, loud) = motion.sample(
            500,
            AudioLevels {
                bass: 0.5,
                ..silent
            },
        );
        assert_eq!(loud.scale, 1.15);
        assert_eq!(loud.brightness, 1.2);
        assert_eq!(
            motion.sample(
                500,
                AudioLevels {
                    treble: 1.0,
                    ..silent
                }
            ),
            (rise, pose)
        );
    }

    #[test]
    fn a_flight_tracks_playback_and_scales_with_its_picture() {
        let lyrics = Lyrics::new();
        let metrics = ApproxMetrics::default();
        let theme = Theme {
            decorations_frame_px: Some((1200.0, 300.0)),
            decorations: vec![Decoration {
                offset_px: (400.0, 0.0),
                size_px: (100.0, 20.0),
                flight: Some(Flight {
                    travel_px: (-200.0, 60.0),
                    delay_ms: 300,
                    duration_ms: 1000,
                    period_ms: 3000,
                }),
                ..Decoration::default()
            }],
            ..Theme::default()
        };
        let builder = Builder::new(&lyrics, &theme, &metrics, 600, 300);
        let mut cursor = lyrics.cursor();
        let mut at = |ms| {
            builder
                .build(ms, &mut cursor)
                .cmds
                .into_iter()
                .find_map(|cmd| match cmd {
                    Cmd::Sprite { rect, opacity, .. } => Some((rect, opacity)),
                    _ => None,
                })
        };
        assert_eq!(at(200), None);
        assert!(at(350).unwrap().1 < 0.5);
        let middle = Some((Rect::new(150.0, 15.0, 50.0, 10.0), 1.0));
        assert_eq!(at(800), middle);
        assert_eq!(at(800), middle);
        assert!(at(1250).unwrap().1 < 0.5);
        assert_eq!(at(1300), None);
        assert_eq!(at(3800), middle);
        assert_eq!(at(800), middle);
    }

    #[test]
    fn the_pictures_of_the_frame_stay_when_there_is_no_line() {
        let at = |place, image, over_text| Decoration {
            place,
            image,
            over_text,
            size_px: (10.0, 10.0),
            ..Decoration::default()
        };
        let theme = Theme {
            artwork: false,
            backdrop: Some(Color::rgb(0.1, 0.1, 0.1)),
            panel_radius: 8.0,
            decorations: vec![
                at(PlaceBox::Frame, 0, false),
                at(PlaceBox::Panel, 1, true),
                at(PlaceBox::Line, 2, true),
                at(PlaceBox::Block, 3, false),
            ],
            ..Theme::default()
        };
        // The commands in order, with the number of each picture.
        let drawn = |scene: &Scene| -> Vec<String> {
            let mut kinds: Vec<String> = Vec::new();
            for cmd in &scene.cmds {
                let kind = match cmd {
                    Cmd::Panel { .. } => "panel".to_string(),
                    Cmd::Sprite { image, .. } => format!("{image}"),
                    _ => "text".to_string(),
                };
                if kinds.last() != Some(&kind) {
                    kinds.push(kind);
                }
            }
            kinds
        };

        let lyrics = lyrics_with_two_lines();
        let first = lyrics.lines[0].start_ms;
        assert!(first > 0);
        let scene = build_at(&lyrics, &theme, first + 100);
        assert_eq!(drawn(&scene), ["panel", "0", "3", "text", "1", "2"]);
        // Before the first line, and with a notice in place of a song.
        let scene = build_at(&lyrics, &theme, first - 1);
        assert_eq!(scene.line_index, None);
        assert_eq!(drawn(&scene), ["panel", "0", "1"]);
        let scene = Builder::new(&Lyrics::new(), &theme, &ApproxMetrics::default(), 800, 200)
            .with_notice(Some("nothing to show"))
            .build(0, &mut Cursor::new());
        assert_eq!(drawn(&scene), ["panel", "0", "text", "1"]);
    }

    #[test]
    fn smaller_text_gets_a_thinner_stroke() {
        let mut line = full_line();
        line.text = "漢字".into();
        let lyrics = Lyrics {
            lines: vec![line, Line::plain("x", 5_000, 6_000)],
            ..Lyrics::new()
        };
        let theme = Theme {
            font_px: 60.0,
            translation_px: 30.0,
            romanization_px: 20.0,
            outline: Some(Outline {
                px: 6.0,
                ..Outline::default()
            }),
            line_styles: vec![LineStyle {
                line: 0,
                sung: None,
                unsung: None,
                font_px: Some(90.0),
            }],
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &theme, 1_500);
        let strokes = |wanted: char| -> Vec<f32> {
            let of = |cmd: &Cmd| match cmd {
                Cmd::Glyph { ch, stroke_px, .. } if *ch == wanted => Some(*stroke_px),
                _ => None,
            };
            let mut found: Vec<f32> = scene.cmds.iter().filter_map(of).collect();
            found.retain(|px| *px > 0.0);
            found
        };
        // The stroke the package names goes with its text. A line that is larger
        // keeps it, and so does the next line.
        assert_eq!(strokes('漢'), [6.0]);
        assert_eq!(strokes('x'), [6.0]);
        // The reading is half of the 90 px line.
        assert_eq!(strokes('か'), [4.5]);
        assert_eq!(strokes('t'), [3.0]);
        assert_eq!(strokes('r'), [2.0]);
    }

    #[test]
    fn centring_puts_the_block_in_the_middle() {
        let mut lyrics = Lyrics {
            lines: vec![Line::plain("one", 0, 1000), Line::plain("two", 1000, 2000)],
            ..Lyrics::new()
        };
        lyrics.normalize();

        let centred = Theme {
            center_vertically: true,
            lines_ahead: 1,
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &centred, 100);
        let (top, bottom) = text_bounds(&scene);
        let centre = (top + bottom) / 2.0;
        assert!(
            (centre - 540.0).abs() <= 1.0,
            "the block centre is {centre}, not the frame centre"
        );

        // Without the flag the same text hangs below the anchor and fills the
        // lower half of the frame.
        let anchored = Theme {
            center_vertically: false,
            lines_ahead: 1,
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &anchored, 100);
        let (top, _) = text_bounds(&scene);
        assert!(top > 600.0, "anchored layout starts low, at {top}");
    }

    /// Where the words are; the shadow is drawn around them.
    fn text_bounds(scene: &Scene) -> (f32, f32) {
        let mut top = f32::MAX;
        let mut bottom = f32::MIN;
        for cmd in &scene.cmds {
            if let Cmd::Glyph {
                rect,
                layer: Layer::Text,
                ..
            } = cmd
            {
                top = top.min(rect.y);
                bottom = bottom.max(rect.y + rect.h);
            }
        }
        (top, bottom)
    }

    #[test]
    fn centring_moves_what_belongs_to_the_words_and_nothing_else() {
        let decoration = |place| Decoration {
            image: 0,
            place,
            at: (0.0, 0.0),
            offset_px: (0.0, 0.0),
            size_px: (10.0, 10.0),
            over_text: true,
            opacity: 1.0,
            flight: None,
            motion: None,
        };
        let anchored = Theme {
            backdrop: Some(Color::rgb(0.0, 0.0, 0.0)),
            decorations: vec![
                decoration(PlaceBox::Frame),
                decoration(PlaceBox::Panel),
                decoration(PlaceBox::Line),
                decoration(PlaceBox::Block),
            ],
            emit: Some(Emit {
                image: 1,
                ..Emit::default()
            }),
            ..Theme::default()
        };
        let centred = Theme {
            center_vertically: true,
            ..anchored.clone()
        };
        let lyrics = lyrics_with_two_lines();
        let at = lyrics.lines[0].start_ms + 100;
        let before = build_at(&lyrics, &anchored, at);
        let after = build_at(&lyrics, &centred, at);
        assert_eq!(before.cmds.len(), after.cmds.len());

        let offset = text_bounds(&after).0 - text_bounds(&before).0;
        assert!(offset < -10.0, "the block moved up, by {offset}");
        let moved: Vec<(usize, f32)> = before
            .cmds
            .iter()
            .zip(&after.cmds)
            .filter_map(|(before, after)| match (before, after) {
                (Cmd::Sprite { rect: a, image, .. }, Cmd::Sprite { rect: b, .. }) => {
                    Some((*image, b.y - a.y))
                }
                _ => None,
            })
            .collect();
        let particles: Vec<f32> = moved
            .iter()
            .filter(|(image, _)| *image == 1)
            .map(|(_, by)| *by)
            .collect();
        assert!(!particles.is_empty());
        assert!(particles.iter().all(|by| (by - offset).abs() < 0.01));
        let decorations: Vec<f32> = moved
            .iter()
            .filter(|(image, _)| *image == 0)
            .map(|(_, by)| *by)
            .collect();
        assert_eq!(
            decorations,
            [0.0, 0.0, offset, offset],
            "frame and panel stay, line and block follow the words"
        );
        assert!(matches!(
            (&before.cmds[1], &after.cmds[1]),
            (Cmd::Rect { rect: a, .. }, Cmd::Rect { rect: b, .. }) if a == b
        ));
    }

    #[test]
    fn centring_keeps_the_slide_of_an_arriving_line() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme {
            center_vertically: true,
            lines_ahead: 0,
            transition: Some(Transition {
                fade_ms: 200,
                slide_px: 40.0,
                out_ms: 0,
            }),
            ..Theme::default()
        };
        let start = lyrics.lines[0].start_ms;
        let arriving = text_bounds(&build_at(&lyrics, &theme, start + 100)).0;
        let settled = text_bounds(&build_at(&lyrics, &theme, start + 300)).0;
        assert!(
            (arriving - settled - 20.0).abs() < 0.01,
            "half way in, the line is 20 px low: {arriving} against {settled}"
        );
    }

    #[test]
    fn centring_also_places_the_gap_dots_and_the_notice() {
        let theme = Theme {
            center_vertically: true,
            artwork: false,
            interlude: Some(Interlude::default()),
            ..Theme::default()
        };
        // Before the first line there is nothing but the dots.
        let lyrics = Lyrics {
            lines: vec![Line::plain("one", 5_000, 6_000)],
            ..Lyrics::new()
        };
        let scene = build_at(&lyrics, &theme, 1_000);
        let dots: Vec<&Rect> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Panel { rect, .. } => Some(rect),
                _ => None,
            })
            .collect();
        assert!(!dots.is_empty());
        for dot in dots {
            assert!((dot.y + dot.h * 0.5 - 540.0).abs() <= 1.0, "{dot:?}");
        }

        let empty = Lyrics::new();
        let metrics = ApproxMetrics::default();
        let scene = Builder::new(&empty, &theme, &metrics, 1920, 1080)
            .with_notice(Some("looking up lyrics"))
            .build(0, &mut empty.cursor());
        let (top, bottom) = text_bounds(&scene);
        assert!(((top + bottom) / 2.0 - 540.0).abs() <= 1.0);
    }

    #[test]
    fn before_first_line_is_empty() {
        let lyrics = lyrics_with_two_lines();
        // Artwork is on by default and legitimately paints before the first
        // line, so pin it off to assert the "nothing at all" case.
        let theme = Theme {
            artwork: false,
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &theme, 0);
        assert!(scene.cmds.is_empty());
        assert_eq!(scene.line_index, None);
    }

    #[test]
    fn artwork_backdrop_precedes_the_text() {
        let lyrics = lyrics_with_two_lines();
        let scene = build_at(&lyrics, &Theme::default(), 0);
        assert!(matches!(scene.cmds.first(), Some(Cmd::Backdrop { .. })));
        assert!(!scene.cmds.iter().any(|c| matches!(c, Cmd::Glyph { .. })));
    }

    #[test]
    fn karaoke_wipes_left_to_right() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme::default();
        let glyphs_at = |time_ms: i64| {
            let scene = build_at(&lyrics, &theme, time_ms);
            scene
                .glyphs_in(Layer::Text)
                .into_iter()
                .filter_map(|c| match c {
                    Cmd::Glyph { wipe, .. } => *wipe,
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        // Line 0 runs from 1000 to 3000, so both samples share one x0.
        let early = glyphs_at(1500);
        let late = glyphs_at(2500);
        let (Some(early), Some(late)) = (early.first(), late.first()) else {
            panic!("the active line carries a wipe");
        };
        assert!(late.x > early.x, "{} should pass {}", late.x, early.x);
        assert_eq!(early.sung, theme.sung);
        assert!(early.feather > 0.0);
    }

    #[test]
    fn syllables_move_the_wipe_by_their_share() {
        let mut lyrics = Lyrics {
            lines: vec![Line::from_syllables(
                vec![
                    Syllable::new("ab", 0, 500),
                    Syllable::new("cd", 500, 500),
                    Syllable::new("ef", 1000, 500),
                ],
                Role::Lead,
            )],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let theme = Theme::default();
        let x_at = |time_ms: i64| {
            let scene = build_at(&lyrics, &theme, time_ms);
            scene
                .glyphs_in(Layer::Text)
                .into_iter()
                .find_map(|c| match c {
                    Cmd::Glyph {
                        wipe: Some(wipe), ..
                    } => Some(wipe.x),
                    _ => None,
                })
                .expect("a karaoke line has a wipe")
        };
        let start = x_at(0);
        let middle = x_at(750);
        let end = x_at(2000);
        assert!(start < middle && middle < end, "{start} {middle} {end}");
        // Halfway through the second syllable: three of six characters are done.
        let width = end - start;
        let fraction = (middle - start) / width;
        assert!((fraction - 0.5).abs() < 0.08, "{fraction}");
    }

    #[test]
    fn a_line_starts_unsung_and_ends_sung() {
        // A word as wide as several bands, and one narrower than a single band.
        for text in ["a long line of text", "i"] {
            let lyrics = Lyrics {
                lines: vec![Line::from_syllables(
                    vec![Syllable::new(text, 1_000, 1_000)],
                    Role::Lead,
                )],
                ..Lyrics::new()
            };
            let theme = Theme {
                shadow: None,
                ..Theme::default()
            };
            // The wipe's band and the box of the text.
            let at = |time_ms: i64| {
                let scene = build_at(&lyrics, &theme, time_ms);
                let mut text_box = (f32::MAX, f32::MIN);
                let mut band = None;
                for cmd in &scene.cmds {
                    if let Cmd::Glyph {
                        rect,
                        wipe: Some(wipe),
                        ..
                    } = cmd
                    {
                        text_box = (text_box.0.min(rect.x), text_box.1.max(rect.right()));
                        band = Some((wipe.x - wipe.feather * 0.5, wipe.x + wipe.feather * 0.5));
                    }
                }
                (band.expect("a sung line has a wipe"), text_box)
            };
            let ((_, right), (text_left, _)) = at(1_000);
            assert!(right <= text_left + 0.01, "{text}: {right} > {text_left}");
            let ((left, _), (_, text_right)) = at(2_000);
            assert!(left >= text_right - 0.01, "{text}: {left} < {text_right}");
            // In between it is where the singer is, and it never goes back.
            let ((left, right), (text_left, text_right)) = at(1_500);
            let middle = (left + right) * 0.5;
            let expected = (text_left + text_right) * 0.5;
            assert!((middle - expected).abs() < 0.01, "{text}: {middle}");
            let mut last = f32::MIN;
            for time_ms in (1_000..=2_000).step_by(10) {
                let ((left, _), _) = at(time_ms);
                assert!(left > last, "{text} at {time_ms}: {left} after {last}");
                last = left;
            }
        }
    }

    #[test]
    fn the_wipe_is_exact_away_from_the_ends() {
        for (sung, total, feather) in [
            (30.0, 200.0, 20.0),
            (10.0, 200.0, 20.0),
            (190.0, 200.0, 20.0),
            (0.0, 200.0, 0.0),
            (200.0, 200.0, 0.0),
            (0.0, 0.0, 0.0),
        ] {
            let offset = wipe_offset(sung, total, feather);
            assert!((offset - sung).abs() < 0.001, "{sung} of {total}: {offset}");
        }
        assert_eq!(wipe_offset(0.0, 200.0, 20.0), -10.0);
        assert_eq!(wipe_offset(5.0, 200.0, 20.0), 0.0);
        assert_eq!(wipe_offset(195.0, 200.0, 20.0), 200.0);
        assert_eq!(wipe_offset(200.0, 200.0, 20.0), 210.0);
        // A band that is wider than the text clears it at both ends all the same.
        assert_eq!(wipe_offset(0.0, 30.0, 100.0), -50.0);
        assert_eq!(wipe_offset(15.0, 30.0, 100.0), 15.0);
        assert_eq!(wipe_offset(30.0, 30.0, 100.0), 80.0);
        // A line without any width still gets a number.
        assert!(wipe_offset(0.0, 0.0, 20.0).is_finite());
    }

    #[test]
    fn translation_is_drawn_below_the_active_line() {
        let mut lyrics = Lyrics {
            lines: vec![Line::plain("hello", 0, 1000)],
            ..Lyrics::new()
        };
        lyrics.lines[0].translation = Some("hola".into());
        lyrics.normalize();
        let scene = build_at(&lyrics, &Theme::default(), 500);
        let translation = scene.glyphs_in(Layer::Translation);
        assert_eq!(translation.len(), 4);
        let text_glyphs = scene.glyphs_in(Layer::Text);
        let active = text_glyphs.first().unwrap();
        let (ay, ty) = match (active, translation[0]) {
            (Cmd::Glyph { rect: a, .. }, Cmd::Glyph { rect: t, .. }) => (a.y, t.y),
            _ => unreachable!(),
        };
        assert!(ty > ay, "translation {ty} should sit below {ay}");
    }

    #[test]
    fn center_alignment_is_symmetric() {
        let lyrics = Lyrics {
            lines: vec![Line::plain("abcd", 0, 1000)],
            ..Lyrics::new()
        };
        let theme = Theme {
            align: Align::Center,
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &theme, 500);
        let glyphs = scene.glyphs_in(Layer::Text);
        let first = match glyphs[0] {
            Cmd::Glyph { rect, .. } => rect.x,
            _ => unreachable!(),
        };
        let last = match glyphs[glyphs.len() - 1] {
            Cmd::Glyph { rect, .. } => rect.right(),
            _ => unreachable!(),
        };
        assert!(((first + last) * 0.5 - 960.0).abs() < 1.0);
    }

    #[test]
    fn cjk_advances_are_wider() {
        let m = ApproxMetrics::default();
        assert!(m.advance_px('\u{6b4c}', 50.0) > m.advance_px('a', 50.0));
        assert!(is_wide('\u{6b4c}'));
        assert!(!is_wide('a'));
    }

    /// Whatever a backend draws has to show up here, or a golden test cannot see
    /// it change. Every scene below differs from the first one in one field.
    #[test]
    fn the_digest_sees_every_field() {
        let colour = Color::rgba(0.1, 0.2, 0.3, 0.4);
        // One colour per channel, each a little off.
        let others = [
            Color { r: 0.5, ..colour },
            Color { g: 0.5, ..colour },
            Color { b: 0.5, ..colour },
            Color { a: 0.5, ..colour },
        ];
        let place = Rect::new(1.0, 2.0, 3.0, 4.0);
        let places = [
            Rect { x: 9.0, ..place },
            Rect { y: 9.0, ..place },
            Rect { w: 9.0, ..place },
            Rect { h: 9.0, ..place },
        ];
        let wipe = Wipe {
            x: 10.0,
            feather: 5.0,
            sung: colour,
        };
        let ramp = Gradient {
            from: colour,
            to: colour,
            x0: 10.0,
            x1: 90.0,
        };
        let backdrop = |opacity: f32, blur: f32, scrim: f32| Cmd::Backdrop {
            opacity,
            blur,
            scrim,
        };
        let panel =
            |rect: Rect, radius: f32, fill: Color, border: Color, border_px: f32| Cmd::Panel {
                rect,
                radius,
                fill,
                border,
                border_px,
            };
        let sprite = |rect: Rect, image: usize, opacity: f32| Cmd::Sprite {
            pose: None,
            rect,
            at: (0.5, 0.5),
            image,
            opacity,
        };
        let glyph = |change: &dyn Fn(&mut Cmd)| {
            let mut cmd = Cmd::Glyph {
                rect: place,
                ch: 'a',
                color: colour,
                layer: Layer::Text,
                size_px: 20.0,
                wipe: Some(wipe),
                stroke_px: 1.0,
                gradient: Some(ramp),
                orientation: GlyphOrientation::Horizontal,
            };
            change(&mut cmd);
            cmd
        };
        let wiped = |wipe: Option<Wipe>| {
            glyph(&|cmd| {
                if let Cmd::Glyph { wipe: field, .. } = cmd {
                    *field = wipe;
                }
            })
        };
        let ramped = |ramp: Option<Gradient>| {
            glyph(&|cmd| {
                if let Cmd::Glyph {
                    gradient: field, ..
                } = cmd
                {
                    *field = ramp;
                }
            })
        };

        // One side or both of its own size, so it matters which of its points is at
        // the corner.
        let hung = |rect: Rect, at: (f32, f32)| Cmd::Sprite {
            pose: None,
            rect,
            at,
            image: 0,
            opacity: 0.5,
        };
        let sizes = [(0.0, 0.0), (0.0, place.h), (place.w, 0.0)];
        let hung = sizes
            .map(|(w, h)| Rect { w, h, ..place })
            .map(|rect| [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)].map(|at| hung(rect, at)));

        let mut cmds = vec![
            backdrop(0.5, 8.0, 0.2),
            backdrop(0.6, 8.0, 0.2),
            backdrop(0.5, 9.0, 0.2),
            backdrop(0.5, 8.0, 0.3),
            Cmd::Rect {
                rect: place,
                color: colour,
            },
            panel(place, 3.0, colour, colour, 1.0),
            panel(place, 4.0, colour, colour, 1.0),
            panel(place, 3.0, colour, colour, 2.0),
            sprite(place, 0, 0.5),
            sprite(place, 1, 0.5),
            sprite(place, 0, 0.6),
            glyph(&|_| {}),
            wiped(None),
            wiped(Some(Wipe { x: 11.0, ..wipe })),
            wiped(Some(Wipe {
                feather: 6.0,
                ..wipe
            })),
            ramped(None),
            ramped(Some(Gradient { x0: 11.0, ..ramp })),
            ramped(Some(Gradient { x1: 91.0, ..ramp })),
            glyph(&|cmd| {
                if let Cmd::Glyph { ch, .. } = cmd {
                    *ch = 'b';
                }
            }),
            glyph(&|cmd| {
                if let Cmd::Glyph { layer, .. } = cmd {
                    *layer = Layer::Translation;
                }
            }),
            glyph(&|cmd| {
                if let Cmd::Glyph { size_px, .. } = cmd {
                    *size_px = 21.0;
                }
            }),
            glyph(&|cmd| {
                if let Cmd::Glyph { stroke_px, .. } = cmd {
                    *stroke_px = 2.0;
                }
            }),
            glyph(&|cmd| {
                if let Cmd::Glyph { orientation, .. } = cmd {
                    *orientation = GlyphOrientation::Vertical;
                }
            }),
            glyph(&|cmd| {
                if let Cmd::Glyph { orientation, .. } = cmd {
                    *orientation = GlyphOrientation::VerticalRotated;
                }
            }),
        ];
        cmds.extend(hung.into_iter().flatten());
        for other in others {
            cmds.push(Cmd::Rect {
                rect: place,
                color: other,
            });
            cmds.push(panel(place, 3.0, other, colour, 1.0));
            cmds.push(panel(place, 3.0, colour, other, 1.0));
            cmds.push(wiped(Some(Wipe {
                sung: other,
                ..wipe
            })));
            cmds.push(ramped(Some(Gradient {
                from: other,
                ..ramp
            })));
            cmds.push(ramped(Some(Gradient { to: other, ..ramp })));
            cmds.push(glyph(&|cmd| {
                if let Cmd::Glyph { color, .. } = cmd {
                    *color = other;
                }
            }));
        }
        for other in places {
            cmds.push(Cmd::Rect {
                rect: other,
                color: colour,
            });
            cmds.push(panel(other, 3.0, colour, colour, 1.0));
            cmds.push(sprite(other, 0, 0.5));
            cmds.push(glyph(&|cmd| {
                if let Cmd::Glyph { rect, .. } = cmd {
                    *rect = other;
                }
            }));
        }

        let mut seen = std::collections::HashMap::new();
        let scene = |cmds: Vec<Cmd>| Scene {
            width: 100,
            height: 50,
            time_ms: 0,
            line_index: None,
            cmds,
        };
        for cmd in &cmds {
            if let Some(same) = seen.insert(scene(vec![cmd.clone()]).digest(), cmd.clone()) {
                panic!("one digest for two commands: {same:?} and {cmd:?}");
            }
        }
        // Every command has a line of its own, or a changed one is hard to find.
        let header = scene(vec![]).digest().lines().count();
        let count = cmds.len();
        assert_eq!(scene(cmds).digest().lines().count(), header + count);
    }

    #[test]
    fn digest_is_stable_for_the_same_frame() {
        let lyrics = lyrics_with_two_lines();
        let a = build_at(&lyrics, &Theme::default(), 1500).digest();
        let b = build_at(&lyrics, &Theme::default(), 1500).digest();
        assert_eq!(a, b);
        let c = build_at(&lyrics, &Theme::default(), 1600).digest();
        assert_ne!(a, c);
    }

    #[test]
    fn shadow_layer_precedes_text_layer() {
        let lyrics = lyrics_with_two_lines();
        let scene = build_at(&lyrics, &Theme::default(), 1500);
        assert!(!scene.glyphs_in(Layer::Shadow).is_empty());
        let first_shadow = scene
            .cmds
            .iter()
            .position(|c| {
                matches!(
                    c,
                    Cmd::Glyph {
                        layer: Layer::Shadow,
                        ..
                    }
                )
            })
            .unwrap();
        let first_text = scene
            .cmds
            .iter()
            .position(|c| {
                matches!(
                    c,
                    Cmd::Glyph {
                        layer: Layer::Text,
                        ..
                    }
                )
            })
            .unwrap();
        assert!(first_shadow < first_text);
    }

    #[test]
    fn blur_produces_a_ring_of_shadow_copies() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme {
            shadow: Some(Shadow {
                dx: 0.0,
                dy: 0.0,
                blur_px: 2.0,
                color: Color::rgb(0.0, 0.0, 0.0),
            }),
            lines_ahead: 0,
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &theme, 1500);
        let shadow = scene.glyphs_in(Layer::Shadow).len();
        let text = scene.glyphs_in(Layer::Text).len();
        assert_eq!(shadow, text * 8, "one halo copy per ring offset");
    }

    #[test]
    fn sharp_shadow_is_a_single_copy() {
        let offsets = shadow_offsets(Shadow {
            dx: 2.0,
            dy: 3.0,
            blur_px: 0.0,
            color: Color::rgb(0.0, 0.0, 0.0),
        });
        assert_eq!(offsets, vec![(2.0, 3.0)]);
        let offsets = shadow_offsets(Shadow {
            dx: 0.0,
            dy: 0.0,
            blur_px: 2.0,
            color: Color::rgb(0.0, 0.0, 0.0),
        });
        assert_eq!(offsets.len(), 8);
        // The ring radius is half the blur, so the rightmost copy sits at 1 px.
        assert!(offsets
            .iter()
            .any(|(x, y)| (*x - 1.0).abs() < 0.001 && y.abs() < 0.001));
    }

    #[test]
    fn color_lerp_hits_both_ends() {
        let a = Color::rgb(0.0, 0.0, 0.0);
        let b = Color::rgb(1.0, 1.0, 1.0);
        assert_eq!(Color::lerp(a, b, 0.0), a);
        assert_eq!(Color::lerp(a, b, 1.0), b);
        assert_eq!(Color::lerp(a, b, 2.0), b);
    }
    #[test]
    fn notice_fills_a_scene_that_has_no_lines() {
        let lyrics = Lyrics::new();
        let theme = Theme {
            artwork: false,
            ..Theme::default()
        };
        let metrics = ApproxMetrics::default();
        let builder = Builder::new(&lyrics, &theme, &metrics, 1920, 1080)
            .with_notice(Some("looking up lyrics"));
        let mut cursor = Cursor::new();
        let scene = builder.build(0, &mut cursor);

        assert!(scene.line_index.is_none());
        let glyphs = scene.glyphs_in(Layer::Text).len();
        assert!(
            glyphs
                >= "looking up lyrics"
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .count()
        );
        assert!(scene.digest().contains("line=-"));

        // Nothing to say takes no room: a decoration hangs on the text box.
        let theme = Theme {
            decorations: vec![Decoration {
                place: PlaceBox::Line,
                ..Decoration::default()
            }],
            ..theme
        };
        for nothing in [None, Some("")] {
            let scene = Builder::new(&lyrics, &theme, &metrics, 1920, 1080)
                .with_notice(nothing)
                .build(0, &mut cursor);
            assert_eq!(scene.cmds, vec![], "{nothing:?}");
        }
    }

    #[test]
    fn notice_never_overlays_an_active_line() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme {
            artwork: false,
            ..Theme::default()
        };
        let metrics = ApproxMetrics::default();

        let mut with_notice_cursor = lyrics.cursor();
        let with_notice = Builder::new(&lyrics, &theme, &metrics, 1920, 1080)
            .with_notice(Some("no synced lyrics found"))
            .build(1500, &mut with_notice_cursor);

        let mut plain_cursor = lyrics.cursor();
        let plain =
            Builder::new(&lyrics, &theme, &metrics, 1920, 1080).build(1500, &mut plain_cursor);

        assert_eq!(with_notice.line_index, Some(0));
        assert_eq!(
            with_notice.glyphs_in(Layer::Text).len(),
            plain.glyphs_in(Layer::Text).len()
        );
    }
    #[test]
    fn duet_lines_hug_their_side() {
        let theme = Theme {
            artwork: false,
            backdrop: None,
            ..Theme::default()
        };
        let margin = theme.margin_px;
        let width = 1920.0f32;

        let only = |line: Line| Lyrics {
            lines: vec![line],
            ..Lyrics::new()
        };
        let bounds = |lyrics: &Lyrics, t: i64| {
            let scene = build_at(lyrics, &theme, t);
            let glyph_rect = |cmd: &&Cmd| -> Rect {
                match cmd {
                    Cmd::Glyph { rect, .. } => *rect,
                    _ => Rect::new(0.0, 0.0, 0.0, 0.0),
                }
            };
            let glyphs = scene.glyphs_in(Layer::Text);
            let first = glyph_rect(glyphs.first().expect("glyphs"));
            let last = glyph_rect(glyphs.last().expect("glyphs"));
            (first.x, last.x + last.w)
        };

        let mut left = Line::plain("left", 1000, 3000);
        left.role = Role::DuetLeft;
        let (left_start, _) = bounds(&only(left), 1500);
        assert!(
            (left_start - margin).abs() < 1.0,
            "left duet starts at the margin, got {left_start}"
        );

        let mut right = Line::plain("right", 1000, 3000);
        right.role = Role::DuetRight;
        let (_, right_end) = bounds(&only(right), 1500);
        assert!(
            (right_end - (width - margin)).abs() < 1.0,
            "right duet ends at the far margin, got {right_end}"
        );

        let lead = Line::plain("lead", 1000, 3000);
        let (lead_start, lead_end) = bounds(&only(lead), 1500);
        assert!(
            lead_start > margin + 1.0,
            "lead is not pushed to the margin"
        );
        assert!(
            lead_end < width - margin - 1.0,
            "lead is not pushed to the far margin"
        );
    }

    #[test]
    fn ruby_is_drawn_above_the_line_at_a_smaller_size() {
        let mut line = Line::plain("東京の夜", 1000, 3000);
        line.ruby = vec![lyra_model::Ruby {
            start: 0,
            len: 2,
            reading: "とうきょう".into(),
        }];
        let lyrics = Lyrics {
            lines: vec![line],
            ..Lyrics::new()
        };
        let theme = Theme {
            artwork: false,
            backdrop: None,
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &theme, 1500);

        let glyphs: Vec<&Cmd> = scene.glyphs_in(Layer::Text);
        let ruby_glyphs: Vec<&Cmd> = scene.glyphs_in(Layer::Translation);
        assert_eq!(glyphs.len(), 4, "four characters on the line");
        assert_eq!(ruby_glyphs.len(), 5, "five kana above it");

        let size_of = |cmd: &&Cmd| match cmd {
            Cmd::Glyph { size_px, .. } => *size_px,
            _ => 0.0,
        };
        let top_of = |cmd: &&Cmd| match cmd {
            Cmd::Glyph { rect, .. } => rect.y,
            _ => 0.0,
        };
        assert!(
            size_of(&ruby_glyphs[0]) < size_of(&glyphs[0]),
            "readings are smaller"
        );
        assert!(
            top_of(&ruby_glyphs[0]) < top_of(&glyphs[0]),
            "readings sit above the line"
        );
    }

    #[test]
    fn a_line_without_ruby_reserves_no_extra_space() {
        let lyrics = lyrics_with_two_lines();
        let theme = Theme {
            artwork: false,
            backdrop: None,
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &theme, 1500);
        assert!(scene.glyphs_in(Layer::Translation).is_empty());
    }

    /// Words that are still to come are often dim, and a halo in the sung colour would
    /// be all that can be seen of them.
    #[test]
    fn the_halo_is_around_what_has_been_sung() {
        let mut lyrics = lyrics_with_two_lines();
        lyrics.lines.truncate(1);
        let lit = Theme {
            artwork: false,
            backdrop: None,
            shadow: None,
            glow: 0.8,
            ..Theme::default()
        };
        // How many copies show in the left half of the frame and in the right one.
        let (start_ms, end_ms) = (lyrics.lines[0].start_ms, lyrics.lines[0].end_ms);
        let halo = |time_ms: i64| {
            let scene = build_at(&lyrics, &lit, time_ms);
            let copies = scene.cmds.iter().filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    layer: Layer::Shadow,
                    color,
                    wipe: Some(wipe),
                    rect,
                    ..
                } => Some((*color, *wipe, *rect)),
                _ => None,
            });
            let mut count = 0;
            let mut lit_at = [0, 0];
            for (color, wipe, rect) in copies {
                assert_eq!(color.a, 0.0, "ahead of the voice");
                assert!(wipe.sung.a > 0.0, "behind it");
                count += 1;
                let middle = rect.x + rect.w * 0.5;
                lit_at[0] += usize::from(middle < wipe.x && middle < 960.0);
                lit_at[1] += usize::from(middle < wipe.x && middle > 960.0);
            }
            // "hello world" is 11 characters, two rings of eight copies each.
            assert_eq!(count, 11 * 16);
            lit_at
        };
        assert_eq!(halo(start_ms), [0, 0]);
        let half = halo((start_ms + end_ms) / 2);
        assert!(half[0] > 0 && half[1] == 0, "{half:?}");
        let whole = halo(end_ms - 1);
        assert!(whole[0] > 0 && whole[1] > 0, "{whole:?}");
    }

    #[test]
    fn a_line_too_wide_for_its_room_is_drawn_smaller_in_its_own_box() {
        let (width, height) = (600u32, 300u32);
        let metrics = ApproxMetrics::default();
        let lyrics = |text: &str, translation: &str| {
            let mut line = Line::plain(text, 1_000, 3_000);
            line.translation = Some(translation.to_string());
            Lyrics {
                lines: vec![line, Line::plain(text, 3_000, 5_000)],
                ..Lyrics::new()
            }
        };
        // Each run of glyphs from the top: where it starts and ends, its size and
        // the middle of its box.
        let runs = |lyrics: &Lyrics, theme: &Theme| {
            let scene = Builder::new(lyrics, theme, &metrics, width, height)
                .build(1_500, &mut lyrics.cursor());
            let mut runs: Vec<(f32, f32, f32, f32)> = Vec::new();
            let text = scene.glyphs_in(Layer::Text);
            for cmd in text.into_iter().chain(scene.glyphs_in(Layer::Translation)) {
                let Cmd::Glyph { rect, size_px, .. } = cmd else {
                    continue;
                };
                let middle = rect.y + rect.h / 2.0;
                match runs.iter_mut().find(|run| (run.3 - middle).abs() < 0.01) {
                    Some(run) => run.1 = run.1.max(rect.right()),
                    None => runs.push((rect.x, rect.right(), *size_px, middle)),
                }
            }
            runs.sort_by(|a, b| a.3.total_cmp(&b.3));
            runs
        };
        let long = "一二三四五六七八九十一二三四五六七八九";
        let translation = "a translation that is too long for the room";
        for align in [Align::Center, Align::Left, Align::Right] {
            let theme = Theme {
                artwork: false,
                shadow: None,
                align,
                ..Theme::default()
            };
            let room = width as f32 - theme.margin_px * 2.0;
            let short = runs(&lyrics("一二三", "short"), &theme);
            let sizes: Vec<f32> = short.iter().map(|run| run.2).collect();
            let full = [theme.font_px, theme.translation_px, theme.font_px];
            assert_eq!(sizes, full, "{align:?}: what fits keeps its size");

            let fitted = runs(&lyrics(long, translation), &theme);
            assert_eq!(fitted.len(), 3, "the line, its translation, the next line");
            let natural = [
                theme.font_px * 19.0,
                theme.translation_px * 0.55 * translation.len() as f32,
                theme.font_px * 19.0,
            ];
            for (index, (start, end, size, middle)) in fitted.into_iter().enumerate() {
                let what = format!("{align:?}, run {index}");
                assert!(
                    (start - theme.margin_px).abs() < 0.01,
                    "{what} starts at {start}"
                );
                assert!((end - start - room).abs() < 0.01, "{what} ends at {end}");
                let expected = full[index] * room / natural[index];
                assert!((size - expected).abs() < 0.01, "{what}: {size} px");
                // It keeps the box of its full size, so nothing moves.
                assert!((middle - short[index].3).abs() < 0.01, "{what} moved");
            }
        }
    }

    #[test]
    fn a_long_line_keeps_its_size_while_the_emphasis_moves() {
        let theme = Theme {
            artwork: false,
            shadow: None,
            emphasis: Some(Emphasis {
                scale: 2.0,
                neighbour_scale: 0.55,
                neighbour_opacity: 0.35,
            }),
            ..Theme::default()
        };
        let syllables = "一二三四五六七八九十一二三四五六七八九"
            .chars()
            .enumerate()
            .map(|(index, ch)| Syllable::new(ch.to_string(), 1_000 + index as i64 * 200, 200))
            .collect();
        let lyrics = Lyrics {
            lines: vec![Line::from_syllables(syllables, Role::Lead)],
            ..Lyrics::new()
        };
        let metrics = ApproxMetrics::default();
        // The size it fits at without the emphasis, which leaves it narrower.
        let fitted = (600.0 - theme.margin_px * 2.0) / 19.0;
        for (time, focus) in [(1_250, 1), (2_850, 9)] {
            let scene =
                Builder::new(&lyrics, &theme, &metrics, 600, 300).build(time, &mut lyrics.cursor());
            let sizes: Vec<f32> = scene
                .glyphs_in(Layer::Text)
                .iter()
                .filter_map(|cmd| match cmd {
                    Cmd::Glyph { size_px, .. } => Some(*size_px),
                    _ => None,
                })
                .collect();
            assert_eq!(sizes.len(), 19);
            for (index, size) in sizes.into_iter().enumerate() {
                let scale = if index == focus { 2.0 } else { 0.55 };
                let expected = fitted * scale;
                assert!(
                    (size - expected).abs() < 0.01,
                    "at {time} ms character {index} is {size} px, not {expected}"
                );
            }
        }
    }

    #[test]
    fn pictures_shrink_in_a_frame_smaller_than_the_one_they_were_sized_for() {
        let corner = |size_px| Decoration {
            place: PlaceBox::Panel,
            at: (1.0, 1.0),
            offset_px: (-8.0, -6.0),
            size_px,
            ..Decoration::default()
        };
        let theme = Theme {
            artwork: false,
            decorations: vec![corner((300.0, 200.0)), corner((0.0, 0.0))],
            decorations_frame_px: Some((1200.0, 300.0)),
            ..Theme::default()
        };
        let placed = |theme: &Theme, width: u32, height: u32| -> Vec<Rect> {
            let metrics = ApproxMetrics::default();
            let scene = Builder::new(&Lyrics::new(), theme, &metrics, width, height)
                .build(0, &mut Cursor::new());
            let sprites = scene.cmds.iter().filter_map(|cmd| match cmd {
                Cmd::Sprite { rect, .. } => Some(*rect),
                _ => None,
            });
            sprites.collect()
        };
        for (width, height, scale) in [
            (1200, 300, 1.0),
            (1920, 1080, 1.0),
            (600, 300, 0.5),
            // The builder scales by the tighter side: the width here, the height after.
            (600, 200, 0.5),
            (2400, 150, 0.5),
        ] {
            let (w, h) = (width as f32, height as f32);
            let rects = placed(&theme, width, height);
            let sized = Rect::new(
                w - 308.0 * scale,
                h - 206.0 * scale,
                300.0 * scale,
                200.0 * scale,
            );
            assert_eq!(rects[0], sized, "{width}x{height}");
            // The backend copies a picture at its own size pixel by pixel, so it
            // stays put.
            let own = Rect::new(w - 8.0, h - 6.0, 0.0, 0.0);
            assert_eq!(rects[1], own, "{width}x{height}");
        }
        // A package that does not say keeps its sizes.
        let fixed = Theme {
            decorations_frame_px: None,
            ..theme
        };
        let rect = Rect::new(600.0 - 308.0, 300.0 - 206.0, 300.0, 200.0);
        assert_eq!(placed(&fixed, 600, 300)[0], rect);
    }

    fn vertical_theme(font_px: f32) -> Theme {
        Theme {
            writing_mode: WritingMode::Vertical,
            artwork: false,
            backdrop: None,
            shadow: None,
            transition: None,
            margin_px: 20.0,
            anchor: 0.8,
            lines_ahead: 1,
            ..Theme::sized(font_px)
        }
    }

    fn build_vertical(
        lyrics: &Lyrics,
        theme: &Theme,
        width: u32,
        height: u32,
        time_ms: i64,
    ) -> Scene {
        let metrics = ApproxMetrics::default();
        Builder::new(lyrics, theme, &metrics, width, height).build(time_ms, &mut lyrics.cursor())
    }

    /// The upright or turned glyphs of the main text pass.
    fn vertical_glyphs(scene: &Scene) -> Vec<(char, Rect, GlyphOrientation, f32)> {
        scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    rect,
                    ch,
                    layer: Layer::Text,
                    orientation,
                    size_px,
                    ..
                } => Some((*ch, *rect, *orientation, *size_px)),
                _ => None,
            })
            .collect()
    }

    fn center_of(rect: &Rect) -> (f32, f32) {
        (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5)
    }

    #[test]
    fn vertical_text_accepts_cjk_and_rejects_other_scripts() {
        // Japanese, Chinese, and a document mixing the two are all eligible.
        assert!(supports_vertical_text("東京の夜、１２３。"));
        assert!(supports_vertical_text("床前明月光，疑是地上霜。"));
        assert!(supports_vertical_text("「さようなら」と 2024 年…ー"));
        assert!(supports_vertical_text("カタカナ"));
        assert!(supports_vertical_text("你好、こんにちは"));
        assert!(supports_vertical_text("2024年"));
        for refused in [
            // Mixing Japanese or Chinese with another language is horizontal.
            "Tokyo 東京",
            "東京 nights",
            "你好世界 Hello",
            "東京―서울",
            "東京と서울",
            "東京Ω",
            "東京Ж",
            "東京مرحبا",
            "東京שלום",
            "東京ไทย",
            "東京नमस्ते",
            "注音ㄅ",
            "ＡＢＣ",
            // Symbols, emoji and non-CJK punctuation are not vertical CJK.
            "東京♪",
            "東京!",
            "東京。\u{1F600}",
        ] {
            assert!(!supports_vertical_text(refused), "{refused:?}");
        }
        // Digits, punctuation, whitespace and kana sound marks do not make a
        // document Japanese or Chinese on their own.
        for no_language in [
            "",
            "0123456789",
            "２０２４",
            "123 ４５６",
            "、。！？「」『』",
            "，．：；…ー・～",
            " \t\u{3000}",
            "ーーー",
            "゛゜",
            "｡､",
        ] {
            assert!(!supports_vertical_text(no_language), "{no_language:?}");
        }
        assert!(!supports_vertical_text(" "));

        // The whole document decides: a Latin translation or an unexpected
        // reading keeps even an otherwise Japanese document horizontal.
        let mut lyrics = Lyrics {
            lines: vec![Line::plain("東京の夜", 0, 2_000)],
            ..Lyrics::new()
        };
        assert!(supports_vertical_layout(&lyrics));
        lyrics.lines[0].translation = Some("Tokyo night".into());
        assert!(!supports_vertical_layout(&lyrics));
        lyrics.lines[0].translation = Some("东京之夜".into());
        assert!(supports_vertical_layout(&lyrics));
        lyrics.lines[0].romanization = Some("Toronto".into());
        assert!(!supports_vertical_layout(&lyrics));
        lyrics.lines[0].romanization = None;
        lyrics.lines[0].ruby.push(lyra_model::Ruby {
            start: 0,
            len: 2,
            reading: "とうきょう".into(),
        });
        assert!(supports_vertical_layout(&lyrics));
        lyrics.lines[0].ruby[0].reading = "Tōkyō".into();
        assert!(!supports_vertical_layout(&lyrics));

        // A digits-only or punctuation-only document is not a Japanese or
        // Chinese lyric, even though every character would fit a column.
        for lines in [
            vec![Line::plain("0123456789", 0, 2_000)],
            vec![
                Line::plain("２０２４", 0, 2_000),
                Line::plain("2025", 2_000, 3_000),
            ],
            vec![Line::plain("、。！？…ー", 0, 2_000)],
            vec![Line::plain("\u{3000}", 0, 500), Line::plain("", 500, 1_000)],
        ] {
            let lyrics = Lyrics {
                lines,
                ..Lyrics::new()
            };
            assert!(!supports_vertical_layout(&lyrics), "{lyrics:?}");
        }

        // A Japanese or Chinese document may contain a line of digits or
        // punctuation; the document as a whole still has its language.
        let with_numerals = Lyrics {
            lines: vec![
                Line::plain("東京の夜", 0, 2_000),
                Line::plain("１２３", 2_000, 3_000),
                Line::plain("、。", 3_000, 4_000),
            ],
            ..Lyrics::new()
        };
        assert!(supports_vertical_layout(&with_numerals));

        // Chinese and Japanese lines may mix, but another language anywhere in
        // the displayed lyric makes the whole document horizontal.
        let mut mixed = Lyrics {
            lines: vec![
                Line::plain("你好、月は美しい", 0, 2_000),
                Line::plain("こんにちは世界", 2_000, 4_000),
            ],
            ..Lyrics::new()
        };
        assert!(supports_vertical_layout(&mixed));
        for other in ["Hello", "안녕하세요", "Привет", "مرحبا", "Γειά", "♪"] {
            mixed.lines.push(Line::plain(other, 4_000, 5_000));
            assert!(!supports_vertical_layout(&mixed), "{other:?}");
            mixed.lines.pop();
        }
        // A document with nothing to show keeps the horizontal notice layout.
        assert!(!supports_vertical_layout(&Lyrics::new()));
    }

    #[test]
    fn vertical_settings_follow_the_actual_writing_direction() {
        let mut lyrics = Lyrics {
            lines: vec![Line::plain("好", 0, 1000), Line::plain("月", 1000, 2000)],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let mut theme = vertical_theme(40.0);
        theme.anchor = 0.2;
        theme.align = Align::Left;
        theme.margin_px = 139.0;
        theme.lines_ahead = 0;
        theme.decorations_frame_px = Some((1000.0, 300.0));
        theme.decorations.push(Decoration {
            size_px: (20.0, 20.0),
            offset_px: (100.0, 0.0),
            flight: Some(Flight {
                travel_px: (0.0, 300.0),
                delay_ms: 0,
                duration_ms: 1000,
                period_ms: 2000,
            }),
            ..Decoration::default()
        });
        theme.vertical = Some(VerticalLayout {
            margin_pct: Some(10.0),
            lines_ahead: Some(1),
            frame_px: Some((600.0, 600.0)),
            fit_flights: true,
        });
        let scene = build_vertical(&lyrics, &theme, 300, 800, 500);
        let glyphs = vertical_glyphs(&scene);
        assert_eq!(glyphs.len(), 2);
        assert!(glyphs[0].1.x > 150.0 && glyphs[1].1.x < 150.0);
        // The em cell starts at 10% of the height. The font's line box
        // extends above and below it, sharing the same centre.
        let first = glyphs[0].1;
        assert!((first.y + first.h * 0.5 - 100.0).abs() < 0.01);
        assert!(scene.cmds.iter().any(|cmd| matches!(cmd,
            Cmd::Sprite { rect, .. } if (rect.x - 30.0).abs() < 0.01
                && rect.y == 400.0 && rect.w == 10.0 && rect.h == 10.0
        )));
        lyrics.lines[1] = Line::plain("Latin", 1000, 2000);
        let fallback = build_vertical(&lyrics, &theme, 300, 800, 500);
        theme.vertical = None;
        theme.writing_mode = WritingMode::Horizontal;
        assert_eq!(fallback, build_vertical(&lyrics, &theme, 300, 800, 500));
    }

    #[test]
    fn vertical_columns_run_top_to_bottom_and_right_to_left() {
        let mut lyrics = Lyrics {
            lines: vec![
                Line::plain("春の夜を歩く", 0, 1_000),
                Line::plain("月がきれいですね", 1_000, 2_000),
            ],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let theme = vertical_theme(80.0);
        let scene = build_vertical(&lyrics, &theme, 500, 800, 100);
        assert_eq!(scene.line_index, Some(0));
        let glyphs: Vec<_> = vertical_glyphs(&scene)
            .into_iter()
            .filter(|(_, _, orientation, _)| *orientation == GlyphOrientation::Vertical)
            .collect();
        let active_text: String = glyphs
            .iter()
            .filter(|(_, _, _, size)| (*size - 80.0).abs() < 0.01)
            .filter_map(|(ch, _, _, _)| Some(*ch))
            .collect();
        // The active line and the preview line may have different colours but
        // both are in Layer::Text; split them by their colour instead.
        let active: Vec<_> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    rect,
                    ch,
                    color,
                    layer: Layer::Text,
                    orientation: GlyphOrientation::Vertical,
                    ..
                } if *color == theme.unsung => Some((*ch, *rect)),
                _ => None,
            })
            .collect();
        let upcoming: Vec<_> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    rect,
                    ch,
                    color,
                    layer: Layer::Text,
                    orientation: GlyphOrientation::Vertical,
                    ..
                } if *color == theme.idle => Some((*ch, *rect)),
                _ => None,
            })
            .collect();
        let _ = active_text;
        assert_eq!(active.len(), 6, "the active column is complete");
        assert_eq!(upcoming.len(), 8, "the preview column is complete");
        let active_chars: String = active.iter().map(|(ch, _)| *ch).collect();
        let upcoming_chars: String = upcoming.iter().map(|(ch, _)| *ch).collect();
        assert_eq!(active_chars, "春の夜を歩く");
        assert_eq!(upcoming_chars, "月がきれいですね");
        for column in [&active, &upcoming] {
            let centers: Vec<(f32, f32)> = column.iter().map(|(_, r)| center_of(r)).collect();
            for pair in centers.windows(2) {
                assert!(
                    pair[1].1 > pair[0].1,
                    "each character sits below the previous one: {centers:?}"
                );
                // ApproxMetrics advances a wide glyph by one em: 80 pixels.
                assert!(
                    (pair[1].1 - pair[0].1 - 80.0).abs() < 0.01,
                    "centres {centers:?}"
                );
            }
            let center_x = centers[0].0;
            assert!(
                centers.iter().all(|(x, _)| (*x - center_x).abs() < 0.01),
                "a column keeps one centre line"
            );
        }
        let active_center = center_of(&active[0].1).0;
        let upcoming_center = center_of(&upcoming[0].1).0;
        assert!(
            active_center > upcoming_center,
            "the active column is right of the following line: {active_center} against {upcoming_center}"
        );
        // The active column's glyphs and the preview line share the default
        // centre alignment, so both runs are centred on the same height.
        let span = |column: &[(char, Rect)]| {
            let first = center_of(&column[0].1).1;
            let last = center_of(&column[column.len() - 1].1).1;
            (first + last) * 0.5
        };
        assert!((span(&active) - span(&upcoming)).abs() < 0.01);
        assert!(glyphs.len() >= 14);
    }

    #[test]
    fn vertical_karaoke_wipes_and_ramps_down_the_column() {
        let mut lyrics = Lyrics {
            lines: vec![Line::plain("春夏秋冬", 0, 1_000)],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let mut theme = vertical_theme(80.0);
        theme.lines_ahead = 0;
        theme.gradient = Some((Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)));
        let read = |time_ms| {
            let scene = build_vertical(&lyrics, &theme, 400, 700, time_ms);
            let main: Vec<(Rect, f32, Option<Gradient>, GlyphOrientation)> = scene
                .cmds
                .iter()
                .filter_map(|cmd| match cmd {
                    Cmd::Glyph {
                        rect,
                        layer: Layer::Text,
                        color,
                        orientation,
                        wipe,
                        gradient,
                        ..
                    } if *color == theme.unsung => Some((
                        *rect,
                        wipe.expect("a karaoke wipe").x,
                        *gradient,
                        *orientation,
                    )),
                    _ => None,
                })
                .collect();
            (main, scene)
        };
        let (early, early_scene) = read(100);
        let (late, _) = read(800);
        assert_eq!(early.len(), 4);
        assert!(early
            .iter()
            .all(|(_, _, _, o)| *o == GlyphOrientation::Vertical));
        let early_boundary = early[0].1;
        let late_boundary = late[0].1;
        assert!(
            late_boundary > early_boundary + 100.0,
            "the boundary travels down: {early_boundary} to {late_boundary}"
        );
        assert!(
            early
                .iter()
                .all(|(_, x, _, _)| (*x - early_boundary).abs() < 0.01),
            "one boundary serves the whole column"
        );
        let first = early[0].0;
        let last = early[3].0;
        // The first cell's centre starts above the boundary; by 800 ms the
        // boundary has passed several whole cells.
        assert!(early_boundary > first.y && early_boundary < first.y + first.h);
        assert!(late_boundary > center_of(&early[2].0).1);
        assert!(late_boundary < last.y + last.h);
        // The ramp spans the column from its top to its bottom and is sampled
        // by y, which the glyphs' vertical orientation asks the renderer to do.
        let ramp = early
            .iter()
            .map(|(_, _, gradient, _)| gradient.expect("a gradient"))
            .fold(None, |agreed: Option<Gradient>, next| {
                if let Some(previous) = agreed {
                    assert_eq!(previous, next);
                }
                Some(next)
            })
            .unwrap();
        assert!(ramp.x0 < ramp.x1);
        assert!((ramp.x1 - ramp.x0 - 320.0).abs() < 0.01);
        let text = early_scene.digest();
        assert!(text.contains("flow vertical"), "{text}");
        assert!(!text.contains("flow vertical-rotated"));
    }

    #[test]
    fn vertical_punctuation_turns_and_commas_move_to_the_upper_right() {
        let mut lyrics = Lyrics {
            lines: vec![Line::plain("あ、い。「う」ー…12３", 0, 2_000)],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let theme = vertical_theme(80.0);
        let scene = build_vertical(&lyrics, &theme, 800, 1_000, 100);
        let main: Vec<(char, Rect, GlyphOrientation)> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    rect,
                    ch,
                    color,
                    layer: Layer::Text,
                    orientation,
                    ..
                } if *color == theme.unsung => Some((*ch, *rect, *orientation)),
                _ => None,
            })
            .collect();
        let get = |wanted: char| {
            main.iter()
                .find(|(ch, _, _)| *ch == wanted)
                .unwrap_or_else(|| panic!("{wanted:?} is drawn"))
        };
        let (normal_x, normal_y) = center_of(&get('あ').1);
        let normal_h = get('あ').1.h;
        for ch in ['、', '。'] {
            let (_, rect, orientation) = get(ch);
            assert_eq!(*orientation, GlyphOrientation::Vertical, "{ch}");
            let (x, y) = center_of(&rect);
            assert!(
                x > normal_x + 20.0,
                "{ch} moves right: {x} against {normal_x}"
            );
            let cell = main
                .iter()
                .position(|(candidate, _, _)| *candidate == ch)
                .unwrap();
            let cell_center = normal_y + cell as f32 * 80.0;
            assert!(
                y < cell_center - 20.0,
                "{ch} moves up from its cell: {y} against {cell_center}"
            );
            assert!(rect.h == normal_h);
        }
        for ch in ['「', '」', 'ー', '…'] {
            assert_eq!(get(ch).2, GlyphOrientation::VerticalRotated, "{ch}");
        }
        assert_eq!(get('あ').2, GlyphOrientation::Vertical);
        for ch in ['1', '2', '３'] {
            let (_, rect, orientation) = get(ch);
            assert_eq!(
                *orientation,
                GlyphOrientation::Vertical,
                "{ch} stands upright"
            );
            assert!((center_of(&rect).0 - normal_x).abs() < 0.01);
            if ch != '３' {
                // A narrow digit is centred in its em cell rather than left-aligned.
                assert!(rect.w < normal_h);
            }
        }
        assert!(main
            .iter()
            .all(|(_, _, o)| *o != GlyphOrientation::Horizontal));
    }

    #[test]
    fn vertical_ruby_and_translations_are_ordered_columns() {
        let mut line = Line::plain("東京", 0, 2_000);
        line.translation = Some("月夜".into());
        line.romanization = Some("とうきょう".into());
        line.ruby.push(lyra_model::Ruby {
            start: 0,
            len: 2,
            reading: "とうきょう".into(),
        });
        let mut lyrics = Lyrics {
            lines: vec![line, Line::plain("星", 2_000, 3_000)],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let mut theme = vertical_theme(80.0);
        theme.translation_px = 30.0;
        theme.romanization_px = 20.0;
        theme.translation_opacity = 1.0;
        theme.romanization_opacity = 1.0;
        let scene = build_vertical(&lyrics, &theme, 900, 900, 100);
        let glyphs: Vec<(char, Rect, Layer, f32, Color)> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    rect,
                    ch,
                    layer,
                    color,
                    size_px,
                    ..
                } => Some((*ch, *rect, *layer, *size_px, *color)),
                _ => None,
            })
            .collect();
        let group = |wanted_layer: Layer, px: f32| -> Vec<(char, Rect)> {
            glyphs
                .iter()
                .filter(|(_, _, layer, size, _)| {
                    *layer == wanted_layer && (*size - px).abs() < 0.01
                })
                .map(|(ch, rect, _, _, _)| (*ch, *rect))
                .collect()
        };
        let base = group(Layer::Text, 80.0);
        let base: Vec<_> = base.into_iter().take(2).collect();
        let reading = group(Layer::Translation, ruby_px(80.0));
        let translation = group(Layer::Translation, 30.0);
        let romanization = group(Layer::Translation, 20.0);
        let upcoming = group(Layer::Text, 80.0)
            .into_iter()
            .filter(|(ch, _)| *ch == '星')
            .collect::<Vec<_>>();
        assert_eq!(base.iter().map(|(c, _)| *c).collect::<String>(), "東京");
        assert_eq!(
            reading.iter().map(|(c, _)| *c).collect::<String>(),
            "とうきょう"
        );
        assert_eq!(
            translation.iter().map(|(c, _)| *c).collect::<String>(),
            "月夜"
        );
        let roman: String = romanization.iter().map(|(c, _)| *c).collect();
        assert!(roman.starts_with("とうきょう"));
        assert_eq!(upcoming.len(), 1);
        let x = |column: &[(char, Rect)]| {
            let x = center_of(&column[0].1).0;
            assert!(
                column
                    .iter()
                    .all(|(_, rect)| (center_of(rect).0 - x).abs() < 0.01),
                "a column shares its centre line"
            );
            x
        };
        let (base_x, ruby_x) = (x(&base), x(&reading));
        let (translation_x, roman_x, next_x) = (
            x(&translation),
            x(&romanization),
            center_of(&upcoming[0].1).0,
        );
        assert!(
            ruby_x > base_x,
            "ruby sits right of its base: {ruby_x} > {base_x}"
        );
        assert!(base_x > translation_x);
        assert!(translation_x > roman_x);
        assert!(roman_x > next_x);
        for column in [&reading, &translation, &romanization] {
            let centers: Vec<f32> = column.iter().map(|(_, r)| center_of(r).1).collect();
            assert!(centers.windows(2).all(|pair| pair[1] > pair[0]));
        }
        // A reading longer than the run it annotates starts at the run's top,
        // with both first cells beginning at the same height.
        let base_first = center_of(&base[0].1).1;
        let ruby_first = center_of(&reading[0].1).1;
        assert!(
            (base_first - 40.0 - (ruby_first - 20.0)).abs() < 0.01,
            "base {base_first}, ruby {ruby_first}"
        );
        assert!(center_of(&reading[reading.len() - 1].1).1 > center_of(&base[1].1).1);
    }

    #[test]
    fn vertical_mode_falls_back_to_horizontal_for_a_mixed_document() {
        let mut lyrics = Lyrics {
            lines: vec![
                Line::plain("東京の夜", 0, 1_000),
                Line::plain("Tokyo nights", 1_000, 2_000),
            ],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let mut theme = vertical_theme(80.0);
        theme.shadow = Some(Shadow::default());
        let mixed = build_vertical(&lyrics, &theme, 900, 700, 100);
        assert_eq!(mixed.line_index, Some(0));
        assert!(mixed.glyphs_in(Layer::Text).iter().all(|cmd| matches!(
            cmd,
            Cmd::Glyph {
                orientation: GlyphOrientation::Horizontal,
                ..
            }
        )));
        // Horizontal lines run left to right within their row.
        let active: Vec<f32> = mixed
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    rect,
                    layer: Layer::Text,
                    color,
                    ..
                } if *color == theme.unsung => Some(rect.x),
                _ => None,
            })
            .collect();
        assert!(
            active.windows(2).all(|pair| pair[1] > pair[0]),
            "{active:?}"
        );

        // Hangul is refused for the same reason; a pure CJK document is vertical.
        let hangul = Lyrics {
            lines: vec![Line::plain("東京 서울", 0, 1_000)],
            ..Lyrics::new()
        };
        assert!(!supports_vertical_layout(&hangul));
        // Digits, punctuation or whitespace alone do not identify a language,
        // so the builder keeps them horizontal even when vertical is requested.
        let horizontal_only = |text: &str| {
            let lyrics = Lyrics {
                lines: vec![Line::plain(text, 0, 1_000)],
                ..Lyrics::new()
            };
            let scene = build_vertical(&lyrics, &theme, 900, 700, 100);
            !scene.cmds.is_empty()
                && scene.glyphs_in(Layer::Text).iter().all(|cmd| {
                    matches!(
                        cmd,
                        Cmd::Glyph {
                            orientation: GlyphOrientation::Horizontal,
                            ..
                        }
                    )
                })
        };
        // Glyphs exist for these characters; an empty or whitespace-only line
        // draws nothing, which is covered by the eligibility tests above.
        for text in ["0123456789", "２０２４", "、。！？…ー", "你好 Hello"] {
            assert!(horizontal_only(text), "{text:?}");
        }
        let japanese = Lyrics {
            lines: vec![Line::plain("東京の夜", 0, 1_000)],
            ..Lyrics::new()
        };
        let vertical = build_vertical(&japanese, &theme, 900, 700, 100);
        assert!(vertical.glyphs_in(Layer::Text).iter().all(|cmd| matches!(
            cmd,
            Cmd::Glyph {
                orientation: GlyphOrientation::Vertical,
                ..
            }
        )));
        // Chinese lyrics and lyrics mixing Japanese with Chinese are vertical too.
        for text in ["床前明月光", "你好、こんにちは"] {
            let lyrics = Lyrics {
                lines: vec![Line::plain(text, 0, 1_000)],
                ..Lyrics::new()
            };
            let scene = build_vertical(&lyrics, &theme, 900, 700, 100);
            let main = vertical_glyphs(&scene);
            assert!(!main.is_empty(), "{text:?}");
            assert!(
                main.iter()
                    .all(|(_, _, orientation, _)| *orientation != GlyphOrientation::Horizontal),
                "{text:?}"
            );
        }
        // WritingMode::Horizontal keeps asking for horizontal even for CJK.
        let horizontal = Theme {
            writing_mode: WritingMode::Horizontal,
            ..theme.clone()
        };
        let scene = build_vertical(&japanese, &horizontal, 900, 700, 100);
        assert!(scene.glyphs_in(Layer::Text).iter().all(|cmd| matches!(
            cmd,
            Cmd::Glyph {
                orientation: GlyphOrientation::Horizontal,
                ..
            }
        )));
    }

    #[test]
    fn vertical_columns_fit_and_centre_across_the_frame() {
        let mut lyrics = Lyrics {
            lines: vec![
                Line::plain("春夏秋冬春夏秋冬", 0, 2_000),
                Line::plain("月", 2_000, 3_000),
            ],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let mut theme = vertical_theme(100.0);
        theme.lines_ahead = 0;
        theme.anchor = 0.9;
        let scene = build_vertical(&lyrics, &theme, 400, 300, 100);
        let main: Vec<_> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    rect,
                    ch,
                    color,
                    layer: Layer::Text,
                    size_px,
                    ..
                } if *color == theme.unsung && *ch != '月' => Some((*rect, *size_px)),
                _ => None,
            })
            .collect();
        assert_eq!(main.len(), 8);
        let fitted = main[0].1;
        assert!(
            fitted < 100.0 && fitted >= 8.0,
            "a long column shrinks: {fitted}"
        );
        // The eight cells fit into the 260 pixels between the margins.
        assert!(fitted * 8.0 <= 260.0 + 0.01, "{} for eight cells", fitted);
        assert!(fitted * 8.0 > 250.0);
        let centers: Vec<(f32, f32)> = main.iter().map(|(r, _)| center_of(r)).collect();
        assert!(centers.iter().all(|(_, y)| *y >= 20.0 && *y <= 280.0));
        assert!(centers.windows(2).all(|pair| pair[1].1 > pair[0].1));

        // A backend that owns its rectangle centres the column block across it,
        // even when the theme's anchor would put it near the right edge.
        let mut centred_theme = theme.clone();
        centred_theme.center_vertically = true;
        centred_theme.lines_ahead = 1;
        let mut wide = lyrics.clone();
        wide.lines[0] = Line::plain("春夏秋冬", 0, 2_000);
        wide.normalize();
        let before = build_vertical(&wide, &theme, 900, 900, 100);
        let after = build_vertical(&wide, &centred_theme, 900, 900, 100);
        let across = |scene: &Scene| {
            let mut left = f32::MAX;
            let mut right = f32::MIN;
            for cmd in &scene.cmds {
                if let Cmd::Glyph {
                    rect,
                    layer: Layer::Text,
                    ..
                } = cmd
                {
                    left = left.min(rect.x);
                    right = right.max(rect.x + rect.w);
                }
            }
            (left, right)
        };
        let (left_before, right_before) = across(&before);
        let (left_after, right_after) = across(&after);
        assert!(left_after < left_before - 10.0);
        assert!((left_after + right_after) * 0.5 > 440.0);
        assert!(
            ((left_after + right_after) * 0.5 - 450.0).abs() <= 1.5,
            "the block is centred across 900 px: {left_after}..{right_after}"
        );
        assert!((right_before - left_after) > 10.0);
    }

    #[test]
    fn vertical_text_keeps_the_shadow_outline_glow_and_emphasis_passes() {
        let line = Line::from_syllables(
            vec![
                Syllable::new("春", 1_000, 500),
                Syllable::new("夏", 1_500, 500),
                Syllable::new("秋", 2_000, 500),
            ],
            Role::Lead,
        );
        let mut lyrics = Lyrics {
            lines: vec![line],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let mut theme = vertical_theme(80.0);
        theme.lines_ahead = 0;
        theme.shadow = Some(Shadow::default());
        theme.outline = Some(Outline {
            px: 3.0,
            color: Color::WHITE,
        });
        theme.glow = 0.7;
        theme.emphasis = Some(Emphasis::default());
        theme.gradient = Some((Color::rgb(1.0, 0.8, 0.2), Color::rgb(1.0, 0.2, 0.2)));
        let scene = build_vertical(&lyrics, &theme, 700, 900, 1_600);
        let all: Vec<_> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    ch,
                    layer,
                    size_px,
                    stroke_px,
                    orientation,
                    gradient,
                    ..
                } => Some((*ch, *layer, *size_px, *stroke_px, *orientation, *gradient)),
                _ => None,
            })
            .collect();
        assert!(!all.is_empty());
        assert!(all
            .iter()
            .all(|entry| entry.4 != GlyphOrientation::Horizontal));
        // The main pass follows the emphasis: the focused second character is
        // twice the size, its neighbours 0.55 of it.
        let main: Vec<_> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    ch,
                    layer: Layer::Text,
                    size_px,
                    stroke_px,
                    gradient: Some(_),
                    ..
                } if *stroke_px == 0.0 => Some((*ch, *size_px)),
                _ => None,
            })
            .collect();
        assert_eq!(main.len(), 3);
        assert!((main[0].1 - 80.0 * 0.55).abs() < 0.01);
        assert!((main[1].1 - 160.0).abs() < 0.01);
        assert!((main[2].1 - 80.0 * 0.55).abs() < 0.01);
        // Shadow copies (including the halo rings), the dilated outline pass and
        // the main pass all survive in the vertical renderer path.
        assert!(all.iter().filter(|entry| entry.1 == Layer::Shadow).count() > 3);
        assert!(all
            .iter()
            .any(|entry| entry.3 > 0.0 && entry.1 == Layer::Text));
        assert!(all
            .iter()
            .all(|entry| entry.5.is_none() || entry.1 == Layer::Text));
        assert!(all.iter().any(|entry| entry.5.is_some()));
    }

    #[test]
    fn vertical_compatibility_forms_follow_unicode_orientation() {
        let mut lyrics = Lyrics {
            lines: vec![Line::plain("日本語︰﹅﹆﹉｜￣", 0, 2_000)],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let theme = vertical_theme(80.0);
        let scene = build_vertical(&lyrics, &theme, 800, 1_000, 100);
        let orientation = |wanted: char| {
            scene
                .cmds
                .iter()
                .find_map(|cmd| match cmd {
                    Cmd::Glyph {
                        ch,
                        color,
                        layer: Layer::Text,
                        orientation,
                        ..
                    } if *ch == wanted && *color == theme.unsung => Some(*orientation),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{wanted:?} is drawn"))
        };
        // These are already vertical presentation forms: rotating them would
        // turn the two-dot leader and sideline marks sideways.
        for upright in ['︰', '﹅', '﹆', '﹉'] {
            assert_eq!(
                orientation(upright),
                GlyphOrientation::Vertical,
                "{upright:?}"
            );
        }
        // UAX #50 marks these Transformed_Rotated; without font substitutions
        // the renderer falls back to turning them clockwise.
        for rotated in ['｜', '￣'] {
            assert_eq!(
                orientation(rotated),
                GlyphOrientation::VerticalRotated,
                "{rotated:?}"
            );
        }
    }

    #[test]
    fn vertical_layout_ignores_hidden_translations_and_romanisations() {
        let mut line = Line::plain("東京の夜", 0, 2_000);
        line.translation = Some("Tokyo night".into());
        line.romanization = Some("Tōkyō night".into());
        let mut lyrics = Lyrics {
            lines: vec![line.clone()],
            ..Lyrics::new()
        };
        lyrics.normalize();
        assert!(!supports_vertical_layout(&lyrics));

        let mut theme = vertical_theme(80.0);
        theme.lines_ahead = 0;
        // Both parts are visible, so their Latin text wins and the document is
        // drawn horizontally.
        let visible = build_vertical(&lyrics, &theme, 600, 800, 100);
        let main = vertical_glyphs(&visible);
        assert_eq!(main.len(), "東京の夜".chars().count());
        assert!(main
            .iter()
            .all(|(_, _, orientation, _)| *orientation == GlyphOrientation::Horizontal));

        // Hiding the translation leaves the Latin romanisation visible, which
        // still keeps the document horizontal.
        theme.translation_px = 0.0;
        let romanised = build_vertical(&lyrics, &theme, 600, 800, 100);
        let main = vertical_glyphs(&romanised);
        assert_eq!(main.len(), "東京の夜".chars().count());
        assert!(main
            .iter()
            .all(|(_, _, orientation, _)| *orientation == GlyphOrientation::Horizontal));

        // Hide both Latin parts and only the Japanese base text is displayed.
        theme.romanization_px = 0.0;
        let japanese_only = build_vertical(&lyrics, &theme, 600, 800, 100);
        let main = vertical_glyphs(&japanese_only);
        assert_eq!(main.len(), "東京の夜".chars().count());
        assert!(main
            .iter()
            .all(|(_, _, orientation, _)| *orientation != GlyphOrientation::Horizontal));
        assert!(!japanese_only.cmds.iter().any(|cmd| matches!(
            cmd,
            Cmd::Glyph {
                layer: Layer::Translation,
                ..
            }
        )));

        // A hidden Latin translation does not matter when the visible
        // romanisation is kana; and a hidden Latin romanisation does not matter
        // when the visible translation is Chinese.
        let mut kana_reading = line.clone();
        kana_reading.romanization = Some("とうきょう".into());
        let mut kana_lyrics = Lyrics {
            lines: vec![kana_reading],
            ..Lyrics::new()
        };
        kana_lyrics.normalize();
        theme.translation_px = 0.0;
        theme.romanization_px = 30.0;
        let scene = build_vertical(&kana_lyrics, &theme, 600, 800, 100);
        assert!(vertical_glyphs(&scene)
            .iter()
            .all(|(_, _, orientation, _)| *orientation != GlyphOrientation::Horizontal));
        assert!(scene.cmds.iter().any(|cmd| matches!(
            cmd,
            Cmd::Glyph {
                layer: Layer::Translation,
                ..
            }
        )));

        let mut chinese_translation = line;
        chinese_translation.translation = Some("东京之夜".into());
        let mut translated = Lyrics {
            lines: vec![chinese_translation],
            ..Lyrics::new()
        };
        translated.normalize();
        theme.translation_px = 30.0;
        theme.romanization_px = 0.0;
        let scene = build_vertical(&translated, &theme, 600, 800, 100);
        assert!(vertical_glyphs(&scene)
            .iter()
            .all(|(_, _, orientation, _)| *orientation != GlyphOrientation::Horizontal));
        assert!(scene.cmds.iter().any(|cmd| matches!(
            cmd,
            Cmd::Glyph {
                layer: Layer::Translation,
                ..
            }
        )));
    }

    #[test]
    fn vertical_duets_keep_their_singer_side_and_centre_along_the_column() {
        let mut left = Line::plain("春の夜", 0, 1_000);
        left.role = Role::DuetLeft;
        left.translation = Some("月夜".into());
        let mut right = Line::plain("月の光", 1_000, 2_000);
        right.role = Role::DuetRight;
        let mut lyrics = Lyrics {
            lines: vec![left, right],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let mut theme = vertical_theme(80.0);
        theme.margin_px = 20.0;
        theme.anchor = 0.5;
        theme.center_vertically = true;
        theme.lines_ahead = 1;
        theme.translation_px = 30.0;
        theme.romanization_px = 0.0;
        let width = 600;
        let height = 800;

        let left_scene = build_vertical(&lyrics, &theme, width, height, 100);
        let active = |scene: &Scene| -> Vec<(char, Rect)> {
            scene
                .cmds
                .iter()
                .filter_map(|cmd| match cmd {
                    Cmd::Glyph {
                        rect,
                        ch,
                        color,
                        layer: Layer::Text,
                        ..
                    } if *color == theme.unsung => Some((*ch, *rect)),
                    _ => None,
                })
                .collect()
        };
        let left_active = active(&left_scene);
        assert_eq!(left_active.len(), 3);
        let left_centres: Vec<(f32, f32)> = left_active
            .iter()
            .map(|(_, rect)| center_of(rect))
            .collect();
        let left_x = left_centres[0].0;
        assert!(
            (left_x - (20.0 + 108.0 * 0.5)).abs() < 0.01,
            "the left singer's column hugs the left margin: {left_x}"
        );
        assert!(left_scene
            .cmds
            .iter()
            .all(|cmd| { !matches!(cmd, Cmd::Glyph { rect, .. } if rect.x < 0.0) }));
        // Along the column the duet follows the theme's alignment (centre),
        // rather than being pushed to the top by its left role.
        let left_mid = (left_centres[0].1 + left_centres[2].1) * 0.5;
        assert!((left_mid - height as f32 * 0.5).abs() < 0.01, "{left_mid}");
        // Its translation and the following preview continue inward to the
        // right, so they stay on screen.
        let part_x = |layer: Layer, color: Option<Color>| -> f32 {
            left_scene
                .cmds
                .iter()
                .find_map(|cmd| match cmd {
                    Cmd::Glyph {
                        rect,
                        layer: found,
                        color: found_color,
                        ..
                    } if *found == layer && color.map_or(true, |wanted| *found_color == wanted) => {
                        Some(center_of(rect).0)
                    }
                    _ => None,
                })
                .expect("a glyph in that column")
        };
        let translation_x = part_x(Layer::Translation, None);
        let preview_x = part_x(Layer::Text, Some(theme.idle));
        assert!(translation_x > left_x, "{translation_x} vs {left_x}");
        assert!(preview_x > translation_x, "{preview_x} vs {translation_x}");
        assert!(preview_x < width as f32);

        let right_scene = build_vertical(&lyrics, &theme, width, height, 1_100);
        let right_active = active(&right_scene);
        assert_eq!(right_active.len(), 3);
        let right_centres: Vec<(f32, f32)> = right_active
            .iter()
            .map(|(_, rect)| center_of(rect))
            .collect();
        let right_x = right_centres[0].0;
        assert!(
            right_x > width as f32 * 0.75,
            "the right singer's column hugs the right margin: {right_x}"
        );
        let right_mid = (right_centres[0].1 + right_centres[2].1) * 0.5;
        assert!(
            (right_mid - height as f32 * 0.5).abs() < 0.01,
            "{right_mid}"
        );
    }

    #[test]
    fn vertical_centring_accounts_for_emphasis_overhang_on_both_sides() {
        let line = Line::from_syllables(
            vec![
                Syllable::new("春", 0, 1_000),
                Syllable::new("夏", 1_000, 1_000),
                Syllable::new("秋", 2_000, 1_000),
            ],
            Role::Lead,
        );
        let mut lyrics = Lyrics {
            lines: vec![line],
            ..Lyrics::new()
        };
        lyrics.normalize();
        let mut theme = vertical_theme(80.0);
        theme.lines_ahead = 0;
        theme.anchor = 0.8;
        theme.center_vertically = true;
        theme.emphasis = Some(Emphasis::default());
        let width = 900;
        let scene = build_vertical(&lyrics, &theme, width, 800, 1_500);
        let main: Vec<Rect> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Glyph {
                    rect,
                    layer: Layer::Text,
                    ..
                } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(main.len(), 3, "only the active line's main pass");
        let left = main.iter().map(|rect| rect.x).fold(f32::MAX, f32::min);
        let right = main
            .iter()
            .map(|rect| rect.right())
            .fold(f32::MIN, f32::max);
        assert!(
            main.iter().any(|rect| rect.w > 100.0),
            "the focus is enlarged"
        );
        let middle = (left + right) * 0.5;
        assert!(
            (middle - width as f32 * 0.5).abs() < 0.01,
            "the visual block is centred at {middle}, not {}",
            width as f32 * 0.5
        );
    }
}
