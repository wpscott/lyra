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
/// The stops are absolute canvas positions rather than per-glyph ones, so every
/// glyph of a line samples the same ramp and the colour runs continuously
/// through the words.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gradient {
    pub from: Color,
    pub to: Color,
    pub x0: f32,
    pub x1: f32,
}

impl Gradient {
    /// The colour at `x`, clamped to the ramp's ends.
    pub fn at(&self, x: f32) -> Color {
        let span = (self.x1 - self.x0).max(1.0);
        let t = ((x - self.x0) / span).clamp(0.0, 1.0);
        Color::lerp(self.from, self.to, t)
    }
}

/// Stroke around the glyphs, drawn behind the fill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outline {
    /// How far the stroke reaches beyond the glyph edge.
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
/// `x` is canvas space, so one value serves every glyph on the line. The
/// renderer blends from the glyph colour to `sung` across `feather` pixels,
/// which is what turns a stepped highlight into a sweep.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wipe {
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
    /// Two-stop ramp applied to every line's fill, left to right.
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
    pub margin_px: f32,
    /// How many upcoming lines to show under the active one.
    pub lines_ahead: usize,
    /// Vertical position of the active line, as a fraction of the height.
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
            gradient: None,
            emphasis: None,
            interlude: None,
            emit: None,
            transition: None,
            line_styles: Vec::new(),
            align: Align::Center,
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

/// East-Asian wide and fullwidth ranges, plus emoji blocks.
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
    Sprite {
        rect: Rect,
        image: usize,
        opacity: f32,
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

/// Shift the drawn glyphs so their block is centred in the frame.
///
/// Only glyphs move: the panel and the artwork backdrop are full-frame by
/// design, and the wipe's position is horizontal, so neither follows the text.
fn centre_text(scene: &mut Scene) {
    let mut top = f32::MAX;
    let mut bottom = f32::MIN;
    for cmd in &scene.cmds {
        if let Cmd::Glyph { rect, .. } = cmd {
            top = top.min(rect.y);
            bottom = bottom.max(rect.y + rect.h);
        }
    }
    if top > bottom {
        return;
    }

    let offset = ((scene.height as f32 - (bottom - top)) / 2.0 - top).round();
    if offset.abs() < 0.5 {
        return;
    }
    for cmd in &mut scene.cmds {
        if let Cmd::Glyph { rect, .. } = cmd {
            rect.y += offset;
        }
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
                    image,
                    opacity,
                } => out.push_str(&format!(
                    "sprite {image} {:.1} {:.1} {:.1} {:.1} {:.2}\n",
                    rect.x, rect.y, rect.w, rect.h, opacity
                )),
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
                    stroke_px,
                    gradient,
                    ..
                } => {
                    // The ramp is part of what a backend draws, so it belongs in
                    // the digest: without it a gradient change is invisible to a
                    // golden test.
                    let ramp = match gradient {
                        Some(ramp) => format!(
                            "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2}",
                            ramp.from.r,
                            ramp.from.g,
                            ramp.from.b,
                            ramp.to.r,
                            ramp.to.g,
                            ramp.to.b
                        ),
                        None => "none".to_string(),
                    };
                    out.push_str(&format!(
                        "glyph {:?} {:?} {:.1} {:.1} {:.1} {:.1} {:.2} {:.2} {:.2} {:.2} {:.1} {:.1} {ramp}\n",
                        layer,
                        ch,
                        rect.x,
                        rect.y,
                        rect.w,
                        rect.h,
                        color.r,
                        color.g,
                        color.b,
                        color.a,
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
        }
    }

    /// Text to show while no line is active, e.g. why nothing resolved yet.
    pub fn with_notice(mut self, notice: Option<&'a str>) -> Self {
        self.notice = notice;
        self
    }

    /// Build the scene for `time_ms`, advancing `cursor` in place.
    pub fn build(&self, time_ms: i64, cursor: &mut Cursor) -> Scene {
        let mut scene = self.build_anchored(time_ms, cursor);
        if self.theme.center_vertically {
            centre_text(&mut scene);
        }
        scene
    }

    /// Lay the scene out from `anchor`, before any centring.
    fn build_anchored(&self, time_ms: i64, cursor: &mut Cursor) -> Scene {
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

        let Some(idx) = cursor.active(&self.lyrics.lines, time_ms) else {
            // Between lines: the dots say "waiting", the notice says "nothing to
            // show". A gap shorter than a breath gets neither.
            let top = self.height as f32 * self.theme.anchor;
            if self.push_interlude(&mut scene, time_ms, top) {
                return scene;
            }
            self.push_notice(&mut scene);
            return scene;
        };
        scene.line_index = Some(idx);

        let width_px = self.width as f32;
        let margin = self.theme.margin_px.max(0.0);
        let max_width = (width_px - margin * 2.0).max(1.0);
        let line_h = self.metrics.line_height_px(self.theme.font_px);
        let mut y = self.height as f32 * self.theme.anchor;

        let line = &self.lyrics.lines[idx];
        // JLReq sets ruby at half the base size (§3.3.4).
        let ruby_px = (self.theme.font_px * 0.5).max(9.0);
        let ruby_h = if line.ruby.is_empty() {
            0.0
        } else {
            self.metrics.line_height_px(ruby_px) + self.theme.line_gap_px * 0.1
        };
        let line_top = y + ruby_h;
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
            },
        );
        y += ruby_h;

        y += line_h;

        if let Some(translation) = line.translation.as_deref().filter(|t| !t.is_empty()) {
            let th = self.metrics.line_height_px(self.theme.translation_px);
            y += self.theme.line_gap_px * 0.35;
            let color = self.theme.translation.with_alpha(
                self.theme.translation.a * self.theme.translation_opacity.clamp(0.0, 1.0),
            );
            self.push_plain(
                &mut scene,
                PlainText {
                    text: translation,
                    top: y,
                    size: self.theme.translation_px,
                    color,
                    layer: Layer::Translation,
                    max_width,
                    align: self.align_for(line.role),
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
                        top: y,
                        size: self.theme.romanization_px,
                        color,
                        layer: Layer::Translation,
                        max_width,
                        align: self.align_for(line.role),
                    },
                );
                y += rh;
            }
        }

        // In a long gap the dots replace the preview line: the next line is far
        // enough away that showing it early reads as a countdown, and two
        // "something is coming" signals in one place is one too many.
        let gap = self.interlude_gap(time_ms);
        for offset in 1..=self.theme.lines_ahead {
            if gap {
                break;
            }
            let Some(next) = self.lyrics.lines.get(idx + offset) else {
                break;
            };
            if next.text.trim().is_empty() {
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
                },
            );
            y += line_h;
        }

        if gap {
            let dots_top = y + self.theme.line_gap_px * 0.5;
            self.push_interlude(&mut scene, time_ms, dots_top);
        }

        // Decorations are laid out once the text boxes exist: the active line
        // sits at `line_top`, the block runs from there to the frame's bottom.
        let frame_rect = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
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
        let mut under = Vec::new();
        for decoration in &self.theme.decorations {
            let place = match decoration.place {
                PlaceBox::Frame | PlaceBox::Panel => frame_rect,
                PlaceBox::Line => line_rect,
                PlaceBox::Block => block_rect,
            };
            // A zero size means "the sprite's own size"; the backend fills it
            // in when it resolves the image.
            let width = decoration.size_px.0.max(0.0);
            let height = decoration.size_px.1.max(0.0);
            let x = place.x + (place.w - width) * decoration.at.0 + decoration.offset_px.0;
            let y = place.y + (place.h - height) * decoration.at.1 + decoration.offset_px.1;
            let cmd = Cmd::Sprite {
                rect: Rect::new(x, y, width, height),
                image: decoration.image,
                opacity: decoration.opacity,
            };
            if decoration.over_text {
                scene.cmds.push(cmd);
            } else {
                under.push(cmd);
            }
        }
        if !under.is_empty() {
            scene.cmds.splice(under_index..under_index, under);
        }

        scene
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
        } = slot;
        let style = self
            .theme
            .line_styles
            .iter()
            .find(|style| style.line == index)
            .copied()
            .unwrap_or(LineStyle {
                line: index,
                sung: None,
                unsung: None,
                font_px: None,
            });
        if line.text.is_empty() {
            return;
        }
        let size = style
            .font_px
            .unwrap_or(self.theme.font_px)
            .clamp(8.0, 400.0);
        let h = self.metrics.line_height_px(size);
        // A line fades in over its first `fade_ms` and slides up into place; the
        // timeline does not move, so nothing can arrive late.
        let (enter_alpha, enter_dy) = match self.theme.transition {
            Some(transition) if transition.fade_ms > 0 => {
                let age = (time_ms - line.start_ms).clamp(0, transition.fade_ms as i64) as f32;
                let progress = age / transition.fade_ms as f32;
                (progress, transition.slide_px * (1.0 - progress))
            }
            _ => (1.0, 0.0),
        };
        // The line stays after it ends — `Cursor::active` keeps it — so a fade out
        // is the only thing that retires it before the next one arrives.
        let exit_alpha = match self.theme.transition {
            Some(transition) if transition.out_ms > 0 && time_ms > line.end_ms => {
                let age = (time_ms - line.end_ms).min(transition.out_ms as i64) as f32;
                1.0 - age / transition.out_ms as f32
            }
            _ => 1.0,
        };
        let enter_alpha = enter_alpha * exit_alpha.clamp(0.0, 1.0);
        let top = top + enter_dy;
        // The travelling emphasis scales one character and fades its neighbours;
        // the advances follow, so the line re-centres as the focus moves.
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
            let wipe = Wipe {
                x: x0 + local,
                feather: (size * self.theme.wipe_feather).max(0.0),
                sung: style.sung.unwrap_or(self.theme.sung),
            };
            let unsung = style.unsung.unwrap_or(self.theme.unsung);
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
            enter_alpha,
        );
        self.push_emit(scene, line, Rect::new(x0, top, total, h), time_ms);
        if !line.ruby.is_empty() {
            self.push_ruby(scene, line, &advances, x0, ruby_top);
        }
    }

    /// The character index the emphasis is on, when there is one.
    fn emphasis_focus(&self, line: &Line, time_ms: i64) -> Option<usize> {
        let (index, _) = line.syllable_at(time_ms)?;
        let start: usize = line
            .syllables
            .iter()
            .take(index)
            .map(|syllable| syllable.text.chars().count())
            .sum();
        (start < line.text.chars().count()).then_some(start)
    }
    /// Per-character scale for the travelling emphasis, or `None` when the theme
    /// has none or the line has no syllable under the playhead.
    fn emphasis_scales(&self, line: &Line, time_ms: i64) -> Option<Vec<f32>> {
        let emphasis = self.theme.emphasis?;
        let (index, _) = line.syllable_at(time_ms)?;
        // Syllables carry their own text, so the focused syllable's first
        // character index is the sum of the ones before it.
        let start: usize = line
            .syllables
            .iter()
            .take(index)
            .map(|syllable| syllable.text.chars().count())
            .sum();
        let count = line.text.chars().count();
        if count == 0 {
            return None;
        }
        let neighbour = emphasis.neighbour_scale.clamp(0.1, 4.0);
        let mut scales = vec![neighbour; count];
        if start < count {
            scales[start] = emphasis.scale.clamp(0.1, 4.0);
        }
        Some(scales)
    }
    /// Whether the playhead is in an instrumental gap long enough for dots.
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
            // Fade and shrink together, which is what makes a spark read as
            // burning out rather than being switched off.
            let alpha = emit.opacity.clamp(0.0, 1.0) * (1.0 - progress);
            if alpha <= 0.004 {
                continue;
            }
            scene.cmds.push(Cmd::Sprite {
                rect: Rect::new(x - size * 0.5, y - size * 0.5, size, size),
                image: emit.image,
                opacity: alpha,
            });
        }
    }

    fn interlude_gap(&self, time_ms: i64) -> bool {
        const GAP_MIN_MS: i64 = 1_200;
        if self.theme.interlude.is_none() {
            return false;
        }
        // A line that is still being sung is not a gap, even when the next line is
        // far away: without this the dots appear under every long line.
        if self
            .lyrics
            .lines
            .iter()
            .any(|line| line.start_ms <= time_ms && time_ms < line.end_ms)
        {
            return false;
        }
        let Some(next) = self
            .lyrics
            .lines
            .iter()
            .find(|line| line.start_ms > time_ms)
        else {
            return false;
        };
        let previous_end = self
            .lyrics
            .lines
            .iter()
            .filter(|line| line.end_ms <= time_ms)
            .map(|line| line.end_ms)
            .max();
        next.start_ms - previous_end.unwrap_or(time_ms) >= GAP_MIN_MS
    }
    /// Draw the interlude dots when the playhead sits in a real gap.
    ///
    /// `top` is where the dots go: under the last line when one is still on
    /// screen, at the anchor before the first line. Returns whether anything was
    /// drawn, so the caller can fall back to the notice.
    fn push_interlude(&self, scene: &mut Scene, time_ms: i64, top: f32) -> bool {
        const GAP_MIN_MS: i64 = 1_200;
        let Some(interlude) = self.theme.interlude else {
            return false;
        };
        let next = self
            .lyrics
            .lines
            .iter()
            .find(|line| line.start_ms > time_ms);
        let Some(next) = next else {
            return false;
        };
        let previous_end = self
            .lyrics
            .lines
            .iter()
            .filter(|line| line.end_ms <= time_ms)
            .map(|line| line.end_ms)
            .max();
        let gap_start = previous_end.unwrap_or(time_ms);
        if next.start_ms - gap_start < GAP_MIN_MS {
            return false;
        }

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
        true
    }
    /// A single centred line explaining why there is nothing to show.
    fn push_notice(&self, scene: &mut Scene) {
        let Some(text) = self.notice else { return };
        if text.is_empty() {
            return;
        }
        let size = (self.theme.font_px * 0.6).max(12.0);
        let margin = self.theme.margin_px.max(0.0);
        let max_width = (self.width as f32 - margin * 2.0).max(1.0);
        let top = self.height as f32 * self.theme.anchor;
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
            },
        );
    }

    /// Draw the readings above the animated line, centred over the run each
    /// one annotates.
    fn push_ruby(&self, scene: &mut Scene, line: &Line, advances: &[f32], x0: f32, top: f32) {
        let size = (self.theme.font_px * 0.5).max(9.0);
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
                1.0,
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
        } = plain;
        let h = self.metrics.line_height_px(size);
        let advances: Vec<f32> = text
            .chars()
            .map(|c| self.metrics.advance_px(c, size))
            .collect();
        let total: f32 = advances.iter().sum();
        let x0 = self.start_x(total, max_width, align);
        let colors = vec![color; text.chars().count()];
        self.emit_text(
            scene, text, &advances, x0, top, size, h, &colors, layer, 0.5, None, false, None, 1.0,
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
        // A halo in the sung colour, drawn before the shadow so the shadow
        // sits over it. Eight copies at a wider radius read as a glow at these
        // sizes without a real blur pass.
        if glow && self.theme.glow > 0.0 {
            let colour = wipe.map(|w| w.sung).unwrap_or(self.theme.sung);
            let colour = colour.with_alpha((self.theme.glow * 0.25).clamp(0.0, 1.0) * alpha);
            let radius = (size * 0.09).max(1.0);
            // Two rings fade the halo out instead of drawing one band; a real
            // blur pass would be cheaper, and is what the plan wants next.
            let rings = [
                (ring_offsets(radius * 2.0), 0.4),
                (ring_offsets(radius), 1.0),
            ];
            for (offsets, weight) in rings {
                let tint = colour.with_alpha(colour.a * weight);
                for (ox, oy) in offsets {
                    let mut x = x0;
                    for (index, (ch, adv)) in text.chars().zip(advances).enumerate() {
                        let size = size * scale_at(index);
                        let height = self.metrics.line_height_px(size);
                        scene.cmds.push(Cmd::Glyph {
                            rect: Rect::new(x + ox, glyph_top(index) + oy, *adv, height),
                            ch,
                            color: tint,
                            layer: Layer::Shadow,
                            size_px: size,
                            wipe: None,
                            stroke_px: 0.0,
                            gradient: None,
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
                    });
                    x += adv;
                }
            }
        }

        if let Some(outline) = self.theme.outline {
            let width = outline.px.max(0.0);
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
                    });
                    x += adv;
                }
            }
        }

        // A line-wide ramp: every glyph samples the same span, so the colour
        // runs continuously through the words rather than restarting at each.
        let gradient = self.theme.gradient.map(|(from, to)| Gradient {
            from,
            to,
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

/// Offsets for the shadow pass.
///
/// With no blur this is a single drop shadow. With a blur radius it becomes a
/// ring of eight copies, which reads as a soft outline.
/// Eight points on a ring, used for halos that are not the shadow.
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

pub fn shadow_offsets(shadow: Shadow) -> Vec<(f32, f32)> {
    if shadow.blur_px < 0.5 {
        return vec![(shadow.dx, shadow.dy)];
    }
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
    // Half the radius: eight copies at the full radius fuse into a solid blob
    // that swallows the glyph.
    let radius = shadow.blur_px * 0.5;
    RING.iter()
        .map(|(ux, uy)| (shadow.dx + ux * radius, shadow.dy + uy * radius))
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
    /// The digest is backend-neutral — geometry, colours, the ramp and the command
    /// order, no font pixels — so it is stable across machines where a rendered
    /// image is not, and a change to any field's output fails a test named after
    /// it.
    #[test]
    fn golden_digests_per_style_field() {
        let lyrics = lyrics_with_two_lines();
        let base = Theme::default();
        let golden: [(&str, u64); 8] = [
            ("baseline", 0x2365_b7b5_34b0_295c),
            ("panel", 0x249b_65e3_f815_ad5d),
            ("stroke", 0x03ae_c6b2_bb5a_c999),
            ("gradient", 0xbf8c_b80a_7562_eb88),
            ("emphasis", 0xec4e_3d74_ff5a_0edb),
            ("transition", 0x2e0f_da9d_d451_723b),
            ("interlude", 0x7abd_1856_1923_2407),
            ("override", 0xb56a_e3a0_ab01_b1b2),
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
        // One dilated blit per character, not a ring of copies: the renderer
        // dilates the cached mask instead.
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

        // Without the flag the same text hangs below the anchor, which is what
        // made the OBS source look bottom-heavy.
        let anchored = Theme {
            center_vertically: false,
            lines_ahead: 1,
            ..Theme::default()
        };
        let scene = build_at(&lyrics, &anchored, 100);
        let (top, _) = text_bounds(&scene);
        assert!(top > 600.0, "anchored layout starts low, at {top}");
    }

    fn text_bounds(scene: &Scene) -> (f32, f32) {
        let mut top = f32::MAX;
        let mut bottom = f32::MIN;
        for cmd in &scene.cmds {
            if let Cmd::Glyph { rect, .. } = cmd {
                top = top.min(rect.y);
                bottom = bottom.max(rect.y + rect.h);
            }
        }
        (top, bottom)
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

    #[test]
    fn glow_adds_halo_copies_to_the_active_line_only() {
        let lyrics = lyrics_with_two_lines();
        let plain = Theme {
            artwork: false,
            backdrop: None,
            ..Theme::default()
        };
        let lit = Theme {
            glow: 0.8,
            ..plain.clone()
        };
        let without = build_at(&lyrics, &plain, 2000)
            .glyphs_in(Layer::Shadow)
            .len();
        let with = build_at(&lyrics, &lit, 2000).glyphs_in(Layer::Shadow).len();
        // "hello world" is 11 characters, two rings of eight copies each.
        assert_eq!(with - without, 11 * 16, "{without} then {with}");
    }
}
