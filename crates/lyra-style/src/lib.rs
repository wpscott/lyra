//! Style packages: a JSON document plus images.
//!
//! A package is data, never code. This crate parses it into typed values,
//! reports what it cannot honour instead of failing silently, and converts the
//! supported subset into a [`lyra_scene::Theme`].

mod schema;

use std::fmt;
use std::path::Path;

use lyra_scene::{Align, Color, Emit, Outline, Shadow, Theme, WritingMode};

/// Schema version this build understands.
pub const SCHEMA_VERSION: u32 = 1;

/// Why a package was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleError {
    pub message: String,
}

impl StyleError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for StyleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StyleError {}

/// A parsed style package.
#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    pub name: String,
    pub palette: Palette,
    pub transparent: TransparentText,
    pub text: TextStyle,
    pub panel: PanelStyle,
    pub layout: LayoutStyle,
    pub parts: Parts,
    /// Travelling emphasis, when the package asked for it.
    pub emphasis: Option<lyra_scene::Emphasis>,
    /// Dots for the gaps between lines.
    pub interlude: Option<lyra_scene::Interlude>,
    /// Sprite particles emitted by a line.
    pub emit: Option<Emit>,
    /// How a line arrives.
    pub transition: Option<lyra_scene::Transition>,
    /// Per-line overrides, by document index.
    pub overrides: Vec<lyra_scene::LineStyle>,
    /// The file `effects.emit.sprite` names, kept until the slots are known.
    pub emit_sprite: Option<String>,
    /// Pictures the package references, in declaration order. The renderer
    /// resolves them by `image`; a missing file is a warning, not an error, so a
    /// package still renders its text without its art.
    pub decorations: Vec<Decoration>,
    /// Everything the package asked for that this build cannot draw yet.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Palette {
    /// Colour stops; the first is used until gradients exist.
    pub sung: Vec<Color>,
    pub unsung: Option<Color>,
    pub idle: Option<Color>,
    pub translation: Option<Color>,
    pub accent: Option<Color>,
}

/// Optional contrast adjustments for hosts that remove the panel.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TransparentText {
    pub outline: Option<Outline>,
    pub unsung: Option<Color>,
    pub idle: Option<Color>,
    pub translation: Option<Color>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextStyle {
    pub family: Option<String>,
    pub fallback_family: Option<String>,
    pub size_px: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    pub glow: Option<f32>,
    pub beat_glow: Option<f32>,
    pub shadow: Option<Option<Shadow>>,
    pub outline: Option<Outline>,
    pub gradient: Vec<Color>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelStyle {
    pub fill: Option<Color>,
    pub radius_px: f32,
    pub border: Option<Color>,
    pub border_px: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayoutStyle {
    pub lines_ahead: usize,
    pub anchor: f32,
    pub margin_px: f32,
    pub align: Align,
    /// Horizontal rows, or vertical right-to-left columns for CJK text.
    pub writing_mode: WritingMode,
    pub vertical: Option<lyra_scene::VerticalLayout>,
    /// Not honoured yet: the builder wraps nothing.
    pub max_width_pct: f32,
    /// The frame the decorations were sized for, if the package says.
    pub frame_px: Option<(f32, f32)>,
}

impl Default for LayoutStyle {
    fn default() -> Self {
        Self {
            lines_ahead: 1,
            anchor: 0.62,
            margin_px: 80.0,
            align: Align::Center,
            writing_mode: WritingMode::Horizontal,
            vertical: None,
            max_width_pct: 100.0,
            frame_px: None,
        }
    }
}

/// One of the texts that go with the lyric line. What is `None` keeps the
/// proportions and the strength of the built-in look.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Part {
    /// Size as a percentage of the lyric line.
    pub size_pct: Option<f32>,
    pub opacity: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Parts {
    pub translation: Option<Part>,
    pub romanization: Option<Part>,
    pub interlude: Option<Part>,
    pub bottom_line: Option<Part>,
}

/// A sprite the package wants drawn, anchored to a layout box.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoration {
    pub image: String,
    /// `panel.top-left`, `line.center`, `frame.bottom`, … One of the nine
    /// compass points of a named box.
    pub anchor: String,
    pub offset_px: (f32, f32),
    pub size_px: (f32, f32),
    /// Optional design size when the host hides the package panel.
    pub transparent_size_px: Option<(f32, f32)>,
    /// `under-text` or `over-text`.
    pub layer: DecorationLayer,
    pub opacity: f32,
    /// One colour per frequency band, low to high. Hosts without a mix draw the image.
    pub spectrum: Vec<Color>,
    pub flight: Option<lyra_scene::Flight>,
    pub motion: Option<lyra_scene::Motion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecorationLayer {
    UnderText,
    OverText,
}

impl Style {
    /// The look the overlay ships, expressed as a package.
    pub fn default_style() -> Self {
        Self {
            name: "Default".into(),
            palette: Palette::default(),
            transparent: TransparentText::default(),
            text: TextStyle {
                size_px: Some(56.0),
                ..TextStyle::default()
            },
            panel: PanelStyle::default(),
            layout: LayoutStyle::default(),
            parts: Parts::default(),
            emphasis: None,
            interlude: None,
            emit: None,
            emit_sprite: None,
            overrides: Vec::new(),
            transition: None,
            decorations: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// Parse a package from JSON text.
    pub fn from_json(text: &str) -> Result<Self, StyleError> {
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|err| StyleError::new(format!("not valid JSON: {err}")))?;
        Self::from_value(&value)
    }

    /// Read and parse a package from its folder or its `style.json`.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, StyleError> {
        let inside = path.as_ref().join("style.json");
        let path = if path.as_ref().is_dir() {
            &inside
        } else {
            path.as_ref()
        };
        let text = std::fs::read_to_string(path)
            .map_err(|err| StyleError::new(format!("cannot read {}: {err}", path.display())))?;
        // The path is reported with the parse failure, so an author knows which
        // file to open rather than which line of which buffer.
        Self::from_json(&text)
            .map_err(|err| StyleError::new(format!("{}: {}", path.display(), err.message)))
    }

    fn from_value(value: &serde_json::Value) -> Result<Self, StyleError> {
        let object = value
            .as_object()
            .ok_or_else(|| StyleError::new("the package must be a JSON object"))?;
        let mut warnings = Vec::new();

        let version = object
            .get("version")
            .and_then(|v| v.as_u64())
            .unwrap_or(SCHEMA_VERSION as u64);
        if version != SCHEMA_VERSION as u64 {
            return Err(StyleError::new(format!(
                "schema version {version} is not {SCHEMA_VERSION}"
            )));
        }

        let name = object
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Untitled")
            .to_string();

        schema::check(object, schema::PACKAGE, "", &mut warnings);

        let palette = parse_palette(object.get("palette"))?;
        let transparent = object
            .get("transparent")
            .map_or_else(TransparentText::default, |v| TransparentText {
                outline: v.get("outline").and_then(parse_outline),
                unsung: v.get("unsung").and_then(color),
                idle: v.get("idle").and_then(color),
                translation: v.get("translation").and_then(color),
            });
        let text = parse_text(object.get("text"))?;
        let panel = parse_panel(object.get("panel"), &mut warnings)?;
        let layout = parse_layout(object.get("layout"), &mut warnings)?;
        let parts = parse_parts(object.get("parts"))?;
        let decorations = parse_decorations(object.get("decorations"), &mut warnings)?;
        let emphasis = parse_emphasis(object.get("effects"), &mut warnings)?;
        let interlude = parse_interlude(object.get("effects"), &mut warnings)?;
        let emit = parse_emit(object.get("effects"), &mut warnings)?;
        let mut transition = parse_transition(object.get("effects"), &mut warnings)?;
        let overrides = parse_overrides(object.get("overrides"), &mut warnings)?;
        if let Some(out) = parse_line_out(object.get("effects"), &mut warnings)? {
            match transition.as_mut() {
                Some(transition) => transition.out_ms = out,
                None => {
                    transition = Some(lyra_scene::Transition {
                        fade_ms: 0,
                        slide_px: 0.0,
                        out_ms: out,
                    })
                }
            }
        }
        // `parse_emit` has vetted the name, so a refused emitter has no sprite.
        let emit_sprite = object
            .get("effects")
            .and_then(|effects| effects.get("emit"))
            .and_then(|emit| emit.get("sprite"))
            .and_then(|sprite| sprite.as_str())
            .filter(|_| emit.is_some())
            .map(str::to_string);

        Ok(Self {
            name,
            palette,
            transparent,
            text,
            panel,
            layout,
            parts,
            emphasis,
            interlude,
            emit,
            emit_sprite,
            transition,
            overrides,
            decorations,
            warnings,
        })
    }

    /// The package's image files, in the order the backend's sprite slots use.
    ///
    /// Decorations come first, in declaration order, and the emit sprite is
    /// appended when it is not already one of them. A host loads exactly this
    /// list, so slot `n` is always the same file.
    ///
    /// Every name is a plain relative path, so joining it to the package's
    /// folder stays inside that folder: parsing drops the others with a warning.
    pub fn image_files(&self) -> Vec<String> {
        let mut files: Vec<String> = self
            .decorations
            .iter()
            .map(|decoration| decoration.image.clone())
            .collect();
        if let Some(sprite) = &self.emit_sprite {
            if !files.iter().any(|file| file == sprite) {
                files.push(sprite.clone());
            }
        }
        files
    }

    /// The slot the emit sprite uses, once [`Self::image_files`] has been loaded.
    pub fn emit_slot(&self) -> Option<usize> {
        let sprite = self.emit_sprite.as_ref()?;
        self.image_files().iter().position(|file| file == sprite)
    }
    /// Convert the supported subset into a fresh theme.
    ///
    /// `base_font_px` is the height-derived size the overlay uses when a package
    /// does not name one; a package that does wins.
    pub fn to_theme(&self, base_font_px: f32) -> Theme {
        let mut theme = Theme {
            font_px: base_font_px.clamp(8.0, 400.0),
            ..Theme::default()
        };
        self.apply_to(&mut theme);
        theme
    }

    /// Layer the package over an existing theme.
    ///
    /// A host starts from its own base (options, window defaults). A colour, the
    /// text size, the panel's fill or an effect that the package does not name stays
    /// the host's. The layout, the panel's edge, the gradient, the pictures and the
    /// single lines are always the package's, named or not: they make one look, and
    /// half of another one would show through.
    pub fn apply_to(&self, theme: &mut Theme) {
        if let Some(size) = self.text.size_px {
            theme.font_px = size.clamp(8.0, 400.0);
        }
        if let Some(stop) = self.palette.sung.first() {
            theme.sung = *stop;
        }
        if let Some(color) = self.palette.unsung {
            theme.unsung = color;
        }
        if let Some(color) = self.palette.idle {
            // The idle colour keeps its own alpha: styles rely on a faint
            // next-line preview, and the default's alpha would override it.
            theme.idle = color;
        }
        if let Some(color) = self.palette.translation {
            theme.translation = color;
        }
        theme.beat_glow = self.text.beat_glow.unwrap_or(0.0).clamp(0.0, 1.0);
        if let Some(glow) = self.text.glow {
            theme.glow = glow.clamp(0.0, 1.0);
        }
        if let Some(shadow) = self.text.shadow {
            theme.shadow = shadow;
        }
        if let Some(outline) = self.text.outline {
            theme.outline = Some(outline);
        }
        // Two stops make a ramp. `text.gradient` wins over the palette's sung
        // stops, because a style that names both means the explicit one.
        let ramp = if self.text.gradient.len() >= 2 {
            Some((self.text.gradient[0], self.text.gradient[1]))
        } else if self.palette.sung.len() >= 2 {
            Some((self.palette.sung[0], self.palette.sung[1]))
        } else {
            None
        };
        theme.gradient = ramp;
        if let Some(emphasis) = self.emphasis {
            theme.emphasis = Some(emphasis);
        }
        if let Some(interlude) = self.interlude {
            theme.interlude = Some(interlude);
        }
        if let (Some(mut emit), Some(slot)) = (self.emit, self.emit_slot()) {
            emit.image = slot;
            theme.emit = Some(emit);
        }
        if let Some(transition) = self.transition {
            theme.transition = Some(transition);
        }
        theme.line_styles = self.overrides.clone();
        theme.decorations = self
            .decorations
            .iter()
            .enumerate()
            .map(|(index, decoration)| lyra_scene::Decoration {
                image: index,
                place: place_of(&decoration.anchor),
                at: at_of(&decoration.anchor),
                offset_px: decoration.offset_px,
                size_px: decoration.size_px,
                over_text: decoration.layer == DecorationLayer::OverText,
                opacity: decoration.opacity,
                flight: decoration.flight,
                motion: decoration.motion,
            })
            .collect();
        theme.decorations_frame_px = self.layout.frame_px;
        if let Some(fill) = self.panel.fill {
            theme.backdrop = Some(fill);
        }
        theme.panel_radius = self.panel.radius_px.max(0.0);
        theme.panel_border = self.panel.border;
        theme.panel_border_px = self.panel.border_px.max(0.0);
        theme.anchor = self.layout.anchor.clamp(0.0, 1.0);
        theme.margin_px = self.layout.margin_px.max(0.0);
        theme.lines_ahead = self.layout.lines_ahead.min(8);
        theme.align = self.layout.align;
        theme.writing_mode = self.layout.writing_mode;
        theme.vertical = self.layout.vertical;
        // The translation and the romanisation are sized against the text, and a
        // package that names no proportions gets those of the built-in look.
        let built_in = Theme::default();
        let translation = self.parts.translation.unwrap_or_default();
        let romanization = self.parts.romanization.unwrap_or_default();
        let text_px = theme.font_px;
        let sized = |part: Part, built_in_px: f32| {
            let share = match part.size_pct {
                Some(percent) => percent / 100.0,
                None => built_in_px / built_in.font_px,
            };
            (text_px * share).clamp(0.0, 400.0)
        };
        theme.translation_px = sized(translation, built_in.translation_px);
        theme.romanization_px = sized(romanization, built_in.romanization_px);
        if let Some(opacity) = translation.opacity {
            theme.translation_opacity = opacity.clamp(0.0, 1.0);
        }
        if let Some(opacity) = romanization.opacity {
            theme.romanization_opacity = opacity.clamp(0.0, 1.0);
        }
    }
}
/// `panel.top-left` -> which box the sprite is positioned against.
fn place_of(anchor: &str) -> lyra_scene::PlaceBox {
    let prefix = anchor.split('.').next().unwrap_or("frame");
    match prefix {
        "panel" => lyra_scene::PlaceBox::Panel,
        "line" => lyra_scene::PlaceBox::Line,
        "block" => lyra_scene::PlaceBox::Block,
        _ => lyra_scene::PlaceBox::Frame,
    }
}

/// `panel.top-left` -> the fraction of the box the sprite hangs from.
fn at_of(anchor: &str) -> (f32, f32) {
    let point = anchor.split('.').nth(1).unwrap_or("top-left");
    let x = if point.contains("left") {
        0.0
    } else if point.contains("right") {
        1.0
    } else {
        0.5
    };
    let y = if point.contains("top") {
        0.0
    } else if point.contains("bottom") {
        1.0
    } else {
        0.5
    };
    (x, y)
}
/// How serious a package problem is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The package will not render as intended.
    Error,
    /// It will render, but something is probably a mistake.
    Warning,
}

/// One problem found in a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub message: String,
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        write!(f, "{label}: {}", self.message)
    }
}

/// Larger than this and a sprite costs more than the frame it decorates.
const MAX_IMAGE_SIDE: u32 = 4096;
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

impl Style {
    /// Everything wrong with a package that is sitting in `directory`.
    ///
    /// Parsing already rejects an unreadable or malformed `style.json`; this
    /// checks the things a parser cannot: that the files it names exist and are a
    /// sane size, and that its anchors are ones the scene knows.
    pub fn check(&self, directory: impl AsRef<Path>) -> Vec<Issue> {
        let directory = directory.as_ref();
        let mut issues = Vec::new();
        for image in self.image_files() {
            let path = directory.join(&image);
            match std::fs::metadata(&path) {
                Ok(meta) => {
                    if meta.len() > MAX_IMAGE_BYTES {
                        issues.push(Issue {
                            severity: Severity::Error,
                            message: format!(
                                "{image} is {} bytes, over the {MAX_IMAGE_BYTES} limit",
                                meta.len()
                            ),
                        });
                    }
                }
                Err(_) => issues.push(Issue {
                    severity: Severity::Error,
                    message: format!("{image} is referenced but missing"),
                }),
            }
        }
        for decoration in &self.decorations {
            if !anchor_is_known(&decoration.anchor) {
                issues.push(Issue {
                    severity: Severity::Error,
                    message: format!(
                        "anchor {:?} is not one of frame/panel/line/block with a compass point",
                        decoration.anchor
                    ),
                });
            }
            if let Some(size) = [Some(decoration.size_px), decoration.transparent_size_px]
                .into_iter()
                .flatten()
                .find(|&(w, h)| w > MAX_IMAGE_SIDE as f32 || h > MAX_IMAGE_SIDE as f32)
            {
                issues.push(Issue {
                    severity: Severity::Warning,
                    message: format!(
                        "{} is drawn at {:?}, larger than {MAX_IMAGE_SIDE} px",
                        decoration.image, size
                    ),
                });
            }
        }
        if let Some(size) = self.text.size_px {
            if !(8.0..=400.0).contains(&size) {
                issues.push(Issue {
                    severity: Severity::Error,
                    message: format!("text.size_px {size} is outside 8..400"),
                });
            }
        }
        if let Some(emit) = self.emit {
            if emit.count > 512 {
                issues.push(Issue {
                    severity: Severity::Warning,
                    message: format!("effects.emit.count {} is capped at 512", emit.count),
                });
            }
        }
        issues
    }
}

/// `panel.top-left`, `line.center`, `frame.bottom`, …
fn anchor_is_known(anchor: &str) -> bool {
    let mut parts = anchor.split('.');
    let place = parts.next().unwrap_or_default();
    let point = parts.next().unwrap_or_default();
    if !matches!(place, "frame" | "panel" | "line" | "block") {
        return false;
    }
    matches!(
        point,
        "top-left"
            | "top"
            | "top-right"
            | "left"
            | "center"
            | "centre"
            | "right"
            | "bottom-left"
            | "bottom"
            | "bottom-right"
    )
}

/// Whether an image name can only mean a file inside the package's folder.
///
/// A package is something people download, and its images are opened as soon as
/// it is selected. A parent folder would let it read files it has no business
/// with, and a `//server/share` path would make Windows sign in to that server.
/// Both separators count on every platform. A colon starts a drive or an
/// alternate stream, so the check refuses it.
fn stays_in_package(image: &str) -> bool {
    image.split(['/', '\\']).all(|part| {
        // `..`, a doubled separator, and what Windows may trim down to them.
        let climbs = part != "." && part.chars().all(|c| matches!(c, '.' | ' '));
        !climbs && !part.contains(':')
    })
}

fn hex(text: &str) -> Option<Color> {
    let hex = text.trim().trim_start_matches("0x").trim_start_matches('#');
    let value = u32::from_str_radix(hex, 16).ok()?;
    let channel = |shift: u32| ((value >> shift) & 0xFF) as f32 / 255.0;
    match hex.len() {
        6 => Some(Color::rgb(channel(16), channel(8), channel(0))),
        8 => Some(Color::rgba(
            channel(24),
            channel(16),
            channel(8),
            channel(0),
        )),
        _ => None,
    }
}

fn color(value: &serde_json::Value) -> Option<Color> {
    value.as_str().and_then(hex)
}

fn stops(value: &serde_json::Value) -> Option<Vec<Color>> {
    match value {
        serde_json::Value::String(text) => hex(text).map(|c| vec![c]),
        serde_json::Value::Array(items) => {
            let colors: Vec<Color> = items.iter().filter_map(color).collect();
            if colors.is_empty() {
                None
            } else {
                Some(colors)
            }
        }
        _ => None,
    }
}

/// A number that is one after rounding as well: `1e99` is none.
fn number(value: &serde_json::Value) -> Option<f32> {
    value.as_f64().map(|v| v as f32).filter(|v| v.is_finite())
}

fn parse_palette(value: Option<&serde_json::Value>) -> Result<Palette, StyleError> {
    let Some(value) = value else {
        return Ok(Palette::default());
    };
    let object = value
        .as_object()
        .ok_or_else(|| StyleError::new("palette must be an object"))?;
    Ok(Palette {
        sung: object.get("sung").and_then(stops).unwrap_or_default(),
        unsung: object.get("unsung").and_then(color),
        idle: object.get("idle").and_then(color),
        translation: object.get("translation").and_then(color),
        accent: object.get("accent").and_then(color),
    })
}

fn parse_text(value: Option<&serde_json::Value>) -> Result<TextStyle, StyleError> {
    let Some(value) = value else {
        return Ok(TextStyle::default());
    };
    let object = value
        .as_object()
        .ok_or_else(|| StyleError::new("text must be an object"))?;
    let mut text = TextStyle::default();
    if let Some(family) = object.get("family").and_then(|v| v.as_str()) {
        text.family = Some(family.to_string());
    }
    if let Some(family) = object.get("fallback_family").and_then(|v| v.as_str()) {
        text.fallback_family = Some(family.to_string());
    }
    text.size_px = object.get("size_px").and_then(number);
    text.bold = object
        .get("bold")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    text.italic = object
        .get("italic")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    text.glow = object.get("glow").and_then(number);
    text.beat_glow = object.get("beat_glow").and_then(number);
    text.shadow = match object.get("shadow") {
        Some(serde_json::Value::Bool(false)) => Some(None),
        Some(serde_json::Value::Bool(true)) => Some(Some(Shadow::default())),
        Some(serde_json::Value::Object(shadow)) => {
            let mut out = Shadow::default();
            if let Some(dx) = shadow.get("dx").and_then(number) {
                out.dx = dx;
            }
            if let Some(dy) = shadow.get("dy").and_then(number) {
                out.dy = dy;
            }
            if let Some(blur) = shadow.get("blur").and_then(number) {
                out.blur_px = blur;
            }
            if let Some(c) = shadow.get("color").and_then(color) {
                out.color = c;
            }
            Some(Some(out))
        }
        _ => None,
    };
    text.outline = object.get("outline").and_then(parse_outline);
    text.gradient = object.get("gradient").and_then(stops).unwrap_or_default();
    Ok(text)
}

fn parse_outline(value: &serde_json::Value) -> Option<Outline> {
    let outline = value.as_object()?;
    let px = outline.get("px").and_then(number).unwrap_or(2.0);
    let color = outline
        .get("color")
        .and_then(color)
        .unwrap_or(Color::rgb(1.0, 1.0, 1.0));
    (px > 0.0).then_some(Outline { px, color })
}

fn parse_panel(
    value: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<PanelStyle, StyleError> {
    let Some(value) = value else {
        return Ok(PanelStyle::default());
    };
    let object = value
        .as_object()
        .ok_or_else(|| StyleError::new("panel must be an object"))?;
    let mut panel = PanelStyle {
        fill: object.get("fill").and_then(color),
        radius_px: object.get("radius_px").and_then(number).unwrap_or(0.0),
        ..PanelStyle::default()
    };
    if let Some(border) = object.get("border").and_then(|v| v.as_object()) {
        panel.border_px = border.get("px").and_then(number).unwrap_or(0.0);
        panel.border = border.get("color").and_then(color);
        if panel.border_px > 0.0 && border.get("color").is_none() {
            warnings.push("panel.border has no colour".into());
        }
    }
    Ok(panel)
}

fn frame_size(
    value: Option<&serde_json::Value>,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<(f32, f32)> {
    let pair = value?.as_array()?;
    let width = number(pair.first()?)?;
    let height = number(pair.get(1)?)?;
    if width > 0.0 && height > 0.0 {
        Some((width, height))
    } else {
        warnings.push(format!("{key} needs a width and a height above 0"));
        None
    }
}

fn parse_layout(
    value: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<LayoutStyle, StyleError> {
    let Some(value) = value else {
        return Ok(LayoutStyle::default());
    };
    let object = value
        .as_object()
        .ok_or_else(|| StyleError::new("layout must be an object"))?;
    let mut layout = LayoutStyle::default();
    layout.lines_ahead = object
        .get("lines_ahead")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(layout.lines_ahead);
    layout.anchor = object
        .get("anchor")
        .and_then(number)
        .unwrap_or(layout.anchor);
    layout.margin_px = object
        .get("margin_px")
        .and_then(number)
        .unwrap_or(layout.margin_px);
    layout.max_width_pct = object
        .get("max_width_pct")
        .and_then(number)
        .unwrap_or(layout.max_width_pct);
    layout.frame_px = frame_size(object.get("frame_px"), "layout.frame_px", warnings);
    if let Some(v) = object.get("vertical").and_then(|v| v.as_object()) {
        let margin_pct = v.get("margin_pct").and_then(number);
        if margin_pct.is_some_and(|pct| !(0.0..=49.0).contains(&pct)) {
            warnings.push("layout.vertical.margin_pct is clamped to 0..49".into());
        }
        layout.vertical = Some(lyra_scene::VerticalLayout {
            fit_flights: v
                .get("fit_flights")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            margin_pct: margin_pct.map(|pct| pct.clamp(0.0, 49.0)),
            lines_ahead: v
                .get("lines_ahead")
                .and_then(|n| n.as_u64())
                .map(|n| n.min(8) as usize),
            frame_px: frame_size(v.get("frame_px"), "layout.vertical.frame_px", warnings),
        });
    }
    if let Some(text) = object.get("align").and_then(|v| v.as_str()) {
        layout.align = match text {
            "left" => Align::Left,
            "right" => Align::Right,
            "center" => Align::Center,
            other => {
                warnings.push(format!(
                    "layout.align {other:?} is not left, center or right"
                ));
                layout.align
            }
        };
    }
    if let Some(text) = object.get("writing_mode").and_then(|v| v.as_str()) {
        layout.writing_mode = match text {
            "horizontal" | "horizontal-tb" => WritingMode::Horizontal,
            "vertical" | "vertical-rl" => WritingMode::Vertical,
            other => {
                warnings.push(format!(
                    "layout.writing_mode {other:?} is not horizontal or vertical"
                ));
                layout.writing_mode
            }
        };
    }
    Ok(layout)
}

fn parse_parts(value: Option<&serde_json::Value>) -> Result<Parts, StyleError> {
    let Some(value) = value else {
        return Ok(Parts::default());
    };
    let object = value
        .as_object()
        .ok_or_else(|| StyleError::new("parts must be an object"))?;
    let mut parts = Parts::default();
    let read = |key: &str| -> Option<Part> {
        let part = object.get(key)?.as_object()?;
        Some(Part {
            size_pct: part.get("size_pct").and_then(number),
            opacity: part.get("opacity").and_then(number),
        })
    };
    parts.translation = read("translation");
    parts.romanization = read("romanization");
    parts.interlude = read("interlude");
    parts.bottom_line = read("bottom_line");
    Ok(parts)
}

/// `overrides`: lines styled differently from the rest.
fn parse_overrides(
    value: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<Vec<lyra_scene::LineStyle>, StyleError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| StyleError::new("overrides must be an array"))?;
    let mut out = Vec::new();
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(line) = object.get("line").and_then(|v| v.as_u64()) else {
            warnings.push("an override has no line index".into());
            continue;
        };
        out.push(lyra_scene::LineStyle {
            line: line as usize,
            sung: object.get("sung").and_then(color),
            unsung: object.get("unsung").and_then(color),
            font_px: object.get("size_px").and_then(number),
        });
    }
    Ok(out)
}
/// `effects.line_out`: a fade after the line ends. `None` means no fade.
fn parse_line_out(
    effects: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<Option<u32>, StyleError> {
    let Some(line_out) = effects.and_then(|effects| effects.get("line_out")) else {
        return Ok(None);
    };
    let kind = line_out
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("fade");
    match kind {
        "none" => Ok(None),
        "fade" => Ok(Some(
            line_out
                .get("ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(160)
                .clamp(0, 4_000) as u32,
        )),
        other => {
            warnings.push(format!(
                "effects.line_out {other:?} is not drawn; using a fade"
            ));
            Ok(Some(160))
        }
    }
}
/// `effects.line_in`: how a line arrives. Only fading transitions are drawn.
fn parse_transition(
    effects: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<Option<lyra_scene::Transition>, StyleError> {
    let Some(line_in) = effects.and_then(|effects| effects.get("line_in")) else {
        return Ok(None);
    };
    let kind = line_in
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("fade");
    match kind {
        "none" => Ok(None),
        "fade" | "fade-slide" => Ok(Some(lyra_scene::Transition {
            fade_ms: line_in
                .get("ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(220)
                .clamp(0, 4_000) as u32,
            slide_px: if kind == "fade-slide" {
                line_in
                    .get("from_px")
                    .and_then(number)
                    .unwrap_or(12.0)
                    .max(0.0)
            } else {
                0.0
            },
            // `effects.line_out` fills this in when the package has one.
            out_ms: 0,
        })),
        "scale-in" | "blur-in" => {
            warnings.push(format!(
                "effects.line_in {kind:?} is not drawn; using a fade instead"
            ));
            Ok(Some(lyra_scene::Transition::default()))
        }
        other => {
            warnings.push(format!("effects.line_in {other:?} is not drawn"));
            Ok(None)
        }
    }
}
/// `effects.emit`: the sparks a line throws off.
fn parse_emit(
    effects: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<Option<Emit>, StyleError> {
    let Some(emit) = effects.and_then(|effects| effects.get("emit")) else {
        return Ok(None);
    };
    let sprite = emit
        .get("sprite")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if sprite.is_empty() {
        warnings.push("effects.emit has no sprite".into());
        return Ok(None);
    }
    if !stays_in_package(&sprite) {
        warnings.push(format!("effects.emit {}", outside(&sprite)));
        return Ok(None);
    }
    if let Some(trigger) = emit.get("trigger").and_then(|v| v.as_str()) {
        if trigger != "line-start" {
            warnings.push(format!(
                "effects.emit.trigger {trigger:?} is not drawn; using line-start"
            ));
        }
    }
    let count = emit.get("count").and_then(|v| v.as_u64()).unwrap_or(24);
    if count > 512 {
        warnings.push("effects.emit count is capped at 512".into());
    }
    let pair_u32 = |key: &str, fallback: (u32, u32)| -> (u32, u32) {
        emit.get(key)
            .and_then(|v| v.as_array())
            .and_then(|a| {
                match (
                    a.first().and_then(|v| v.as_u64()),
                    a.get(1).and_then(|v| v.as_u64()),
                ) {
                    (Some(low), Some(high)) => Some((low as u32, high as u32)),
                    _ => None,
                }
            })
            .unwrap_or(fallback)
    };
    let pair_f32 = |key: &str, fallback: (f32, f32)| -> (f32, f32) {
        emit.get(key)
            .and_then(|v| v.as_array())
            .and_then(
                |a| match (a.first().and_then(number), a.get(1).and_then(number)) {
                    (Some(low), Some(high)) => Some((low, high)),
                    _ => None,
                },
            )
            .unwrap_or(fallback)
    };
    let velocity = emit
        .get("velocity_px_s")
        .and_then(|v| v.as_array())
        .and_then(|axes| {
            let x = axes.first()?.as_array()?;
            let y = axes.get(1)?.as_array()?;
            Some((
                (x.first().and_then(number)?, x.get(1).and_then(number)?),
                (y.first().and_then(number)?, y.get(1).and_then(number)?),
            ))
        })
        .unwrap_or(Emit::default().velocity_px_s);
    Ok(Some(Emit {
        // Resolved by `apply_to` once the package's image order is known.
        image: usize::MAX,
        count: (count as usize).clamp(1, 512),
        lifetime_ms: pair_u32("lifetime_ms", Emit::default().lifetime_ms),
        velocity_px_s: velocity,
        gravity_px_s2: emit
            .get("gravity_px_s2")
            .and_then(number)
            .unwrap_or(Emit::default().gravity_px_s2),
        size_px: pair_f32("size_px", Emit::default().size_px),
        opacity: emit
            .get("opacity")
            .and_then(number)
            .unwrap_or(Emit::default().opacity),
    }))
}
/// `effects.interlude`: three dots while the music plays on.
fn parse_interlude(
    effects: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<Option<lyra_scene::Interlude>, StyleError> {
    let Some(interlude) = effects.and_then(|effects| effects.get("interlude")) else {
        return Ok(None);
    };
    let kind = interlude
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("dots");
    if kind == "none" {
        return Ok(None);
    }
    if kind != "dots" {
        warnings.push(format!(
            "effects.interlude {kind:?} is not drawn; using dots"
        ));
    }
    Ok(Some(lyra_scene::Interlude {
        dots: interlude
            .get("count")
            .and_then(|v| v.as_u64())
            .unwrap_or(3)
            .clamp(1, 8) as usize,
        period_ms: interlude
            .get("period_ms")
            .and_then(|v| v.as_u64())
            .unwrap_or(900)
            .clamp(120, 10_000) as u32,
    }))
}
/// `effects.emphasis`: only `travelling` is drawn; anything else is reported.
fn parse_emphasis(
    effects: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<Option<lyra_scene::Emphasis>, StyleError> {
    let Some(emphasis) = effects.and_then(|effects| effects.get("emphasis")) else {
        return Ok(None);
    };
    let kind = emphasis
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("none");
    match kind {
        "none" => Ok(None),
        "travelling" => Ok(Some(lyra_scene::Emphasis {
            scale: emphasis
                .get("scale")
                .and_then(number)
                .unwrap_or(2.0)
                .clamp(0.1, 4.0),
            neighbour_scale: emphasis
                .get("neighbour_scale")
                .and_then(number)
                .unwrap_or(0.55)
                .clamp(0.1, 4.0),
            neighbour_opacity: emphasis
                .get("neighbour_opacity")
                .and_then(number)
                .unwrap_or(0.35)
                .clamp(0.0, 1.0),
        })),
        "pulse" => {
            warnings.push("effects.emphasis.pulse is not drawn yet; use travelling".into());
            Ok(None)
        }
        other => {
            warnings.push(format!("effects.emphasis {other:?} is not drawn"));
            Ok(None)
        }
    }
}
/// What the author is told about an image [`stays_in_package`] refuses.
fn outside(image: &str) -> String {
    format!("was dropped: {image:?} is not a file inside the package folder")
}

fn parse_flight(
    value: &serde_json::Value,
    warnings: &mut Vec<String>,
) -> Option<lyra_scene::Flight> {
    if value.get("kind").and_then(|v| v.as_str()) != Some("flight") {
        warnings.push("this decoration animation is not drawn yet".into());
        return None;
    }
    let ms = |key: &str| u32::try_from(value.get(key)?.as_u64()?).ok();
    let flight = || {
        let xy = value.get("travel_px")?.as_array()?;
        let duration_ms = ms("duration_ms")?;
        let period_ms = ms("period_ms")?;
        if duration_ms == 0 || period_ms < duration_ms {
            return None;
        }
        Some(lyra_scene::Flight {
            travel_px: (number(xy.first()?)?, number(xy.get(1)?)?),
            delay_ms: ms("delay_ms").unwrap_or(0),
            duration_ms,
            period_ms,
        })
    };
    let result = flight();
    if result.is_none() {
        warnings.push("flight needs travel_px and 0 < duration_ms <= period_ms".into());
    }
    result
}

fn parse_motion(
    value: &serde_json::Value,
    warnings: &mut Vec<String>,
) -> Option<lyra_scene::Motion> {
    use lyra_scene::AudioBand;
    let t = value.as_object()?;
    let amount = |key: &str, limit: f32| {
        t.get(key)
            .and_then(number)
            .unwrap_or(0.0)
            .clamp(-limit, limit)
    };
    let pivot = |i: usize| {
        t.get("pivot")
            .and_then(|v| v.get(i))
            .and_then(number)
            .unwrap_or(0.5)
            .clamp(0.0, 1.0)
    };
    let audio = t.get("audio").and_then(|v| v.as_object());
    let band = audio.and_then(
        |a| match a.get("band").and_then(|v| v.as_str()).unwrap_or("beat") {
            "bass" => Some(AudioBand::Bass),
            "mid" => Some(AudioBand::Mid),
            "treble" => Some(AudioBand::Treble),
            "beat" => Some(AudioBand::Beat),
            other => {
                warnings.push(format!(
                    "unknown audio band {other:?}; use bass, mid, treble or beat"
                ));
                None
            }
        },
    );
    let gain = |key: &str| {
        audio
            .and_then(|a| a.get(key))
            .and_then(number)
            .unwrap_or(0.0)
            .clamp(-1.0, 2.0)
    };
    Some(lyra_scene::Motion {
        pivot: (pivot(0), pivot(1)),
        spin_rpm: amount("spin_rpm", 300.0),
        swing_deg: amount("swing_deg", 180.0),
        float_px: amount("float_px", 4096.0),
        pulse: amount("pulse", 0.9),
        period_ms: t
            .get("period_ms")
            .and_then(|v| v.as_u64())
            .unwrap_or(3000)
            .clamp(100, u32::MAX as u64) as u32,
        band,
        audio_scale: gain("scale"),
        audio_brightness: gain("brightness"),
    })
}

fn parse_decorations(
    value: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Decoration>, StyleError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| StyleError::new("decorations must be an array"))?;
    let mut out = Vec::new();
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(image) = object.get("image").and_then(|v| v.as_str()) else {
            warnings.push("a decoration has no image".into());
            continue;
        };
        if !stays_in_package(image) {
            warnings.push(format!("a decoration {}", outside(image)));
            continue;
        }
        let anchor = object
            .get("anchor")
            .and_then(|v| v.as_str())
            .unwrap_or("panel.top-left")
            .to_string();
        let offset_px = object
            .get("offset_px")
            .and_then(|v| v.as_array())
            .and_then(
                |a| match (a.first().and_then(number), a.get(1).and_then(number)) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                },
            )
            .unwrap_or((0.0, 0.0));
        let size_px = object
            .get("size_px")
            .and_then(|v| v.as_array())
            .and_then(
                |a| match (a.first().and_then(number), a.get(1).and_then(number)) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                },
            )
            .unwrap_or((0.0, 0.0));
        let layer = match object.get("layer").and_then(|v| v.as_str()) {
            Some("under-text") => DecorationLayer::UnderText,
            Some("over-text") | None => DecorationLayer::OverText,
            Some(other) => {
                warnings.push(format!(
                    "a decoration's layer {other:?} is not under-text or over-text"
                ));
                DecorationLayer::OverText
            }
        };
        let opacity = object.get("opacity").and_then(number).unwrap_or(1.0);
        let mut spectrum = object.get("spectrum").and_then(stops).unwrap_or_default();
        if !spectrum.is_empty() && (size_px.0 <= 0.0 || size_px.1 <= 0.0 || spectrum.len() > 128) {
            warnings.push(format!(
                "spectrum on {image:?} needs positive size_px and at most 128 bands"
            ));
            spectrum.clear();
        }
        let mut motion = object
            .get("transform")
            .and_then(|v| parse_motion(v, warnings));
        if !spectrum.is_empty() && motion.is_some() {
            warnings.push("spectrum bars replace the picture and cannot use transform".into());
            motion = None;
        }
        out.push(Decoration {
            image: image.to_string(),
            anchor,
            offset_px,
            size_px,
            transparent_size_px: frame_size(
                object.get("transparent_size_px"),
                "decorations.transparent_size_px",
                warnings,
            ),
            layer,
            opacity,
            spectrum,
            motion,
            flight: object
                .get("animation")
                .and_then(|v| parse_flight(v, warnings)),
        });
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package() -> &'static str {
        r##"{
            "version": 1,
            "name": "Test",
            "palette": {
                "sung": ["#C8324E", "#E5536B"],
                "unsung": "#7C6F76F0",
                "idle": "#A79EA6",
                "accent": "#E8D3A3"
            },
            "text": { "family": "Yu Mincho", "size_px": 40, "bold": true, "glow": 0.4 },
            "panel": { "fill": "#FDFBF7F0", "border": { "px": 4, "color": "#463C42" }, "radius_px": 40 },
            "layout": { "lines_ahead": 2, "anchor": 0.3, "margin_px": 40, "align": "right" },
            "parts": { "translation": { "size_pct": 55, "opacity": 0.8 } },
            "decorations": [
                { "image": "rose.png", "anchor": "panel.top-left", "offset_px": [18, -62], "size_px": [190, 133], "layer": "over-text" }
            ]
        }"##
    }

    #[test]
    fn a_package_parses_into_typed_fields() {
        let style = Style::from_json(package()).expect("the sample package parses");
        assert_eq!(style.name, "Test");
        assert_eq!(style.palette.sung.len(), 2);
        assert_eq!(style.palette.sung[0], hex("#C8324E").unwrap());
        assert_eq!(style.palette.unsung.unwrap().a, 240.0 / 255.0);
        assert_eq!(style.text.family.as_deref(), Some("Yu Mincho"));
        assert!(style.text.bold);
        assert_eq!(style.panel.radius_px, 40.0);
        assert_eq!(style.panel.border_px, 4.0);
        assert_eq!(style.layout.align, Align::Right);
        assert_eq!(style.layout.lines_ahead, 2);
        let translation = style.parts.translation.expect("the translation part");
        assert_eq!(translation.size_pct, Some(55.0));
        assert_eq!(translation.opacity, Some(0.8));
        assert_eq!(style.decorations.len(), 1);
        assert_eq!(style.decorations[0].image, "rose.png");
        assert_eq!(style.decorations[0].offset_px, (18.0, -62.0));
    }

    #[test]
    fn transparent_text_is_separate_from_the_original_theme() {
        let style = Style::from_json(
            r##"{"version":1,"transparent":{"outline":{"px":2.5,"color":"#162234"},
                "unsung":"#FFFFFFAD","idle":"#CCDDEE","translation":"#EEEEFF"}} "##,
        )
        .unwrap();
        assert!(style.warnings.is_empty());
        assert_eq!(style.transparent.outline.unwrap().px, 2.5);
        assert_eq!(style.transparent.unsung, hex("#FFFFFFAD"));
        assert_eq!(style.transparent.idle, hex("#CCDDEE"));
        assert_eq!(style.transparent.translation, hex("#EEEEFF"));
        assert_eq!(style.to_theme(40.0).outline, None);
    }

    #[test]
    fn an_outline_parses_into_a_stroke() {
        let style =
            Style::from_json(r##"{"version":1,"text":{"outline":{"px":3,"color":"#FFF6EE"}}}"##)
                .unwrap();
        let outline = style.text.outline.expect("an outline");
        assert_eq!(outline.px, 3.0);
        assert_eq!(outline.color, hex("#FFF6EE").unwrap());
        assert!(style.to_theme(40.0).outline.is_some());
        assert!(
            !style.warnings.iter().any(|w| w.contains("outline")),
            "a supported field must not warn: {:?}",
            style.warnings
        );
    }

    #[test]
    fn an_override_reaches_the_theme_by_line_index() {
        let style = Style::from_json(
            r##"{"version":1,"overrides":[{"line":3,"sung":"#FF0000","unsung":"#00FF00","size_px":72}]}"##,
        )
        .unwrap();
        let theme = style.to_theme(40.0);
        assert_eq!(theme.line_styles.len(), 1);
        assert_eq!(theme.line_styles[0].line, 3);
        assert_eq!(theme.line_styles[0].sung, hex("#FF0000"));
        assert_eq!(theme.line_styles[0].unsung, hex("#00FF00"));
        assert_eq!(theme.line_styles[0].font_px, Some(72.0));
        assert!(style.warnings.is_empty(), "{:?}", style.warnings);
    }

    #[test]
    fn an_override_without_a_line_is_reported() {
        let style =
            Style::from_json(r##"{"version":1,"overrides":[{"sung":"#FF0000"}]}"##).unwrap();
        assert!(style.overrides.is_empty());
        assert!(style.warnings.iter().any(|w| w.contains("no line index")));
    }

    #[test]
    fn a_gradient_reaches_the_theme() {
        let style = Style::from_json(package()).unwrap();
        let theme = style.to_theme(40.0);
        let (from, to) = theme.gradient.expect("a ramp");
        assert_eq!(from, hex("#C8324E").unwrap());
        assert_eq!(to, hex("#E5536B").unwrap());
        assert_eq!(theme.decorations.len(), 1, "a decoration reaches the theme");
        assert!(
            !style.warnings.iter().any(|w| w.contains("gradient")),
            "a drawn field must not warn: {:?}",
            style.warnings
        );

        // One that is named as such goes before the two colours of the palette.
        let text = r##""text": { "gradient": ["#00FF00", "#0000FF"],"##;
        let both = package().replace(r#""text": {"#, text);
        let style = Style::from_json(&both).unwrap();
        let wanted = hex("#00FF00").zip(hex("#0000FF"));
        assert_eq!(style.to_theme(40.0).gradient, wanted);
    }

    #[test]
    fn the_theme_takes_the_supported_subset() {
        let style = Style::from_json(package()).unwrap();
        let theme = style.to_theme(64.0);
        assert_eq!(theme.font_px, 40.0);
        assert_eq!(theme.panel_radius, 40.0);
        assert_eq!(theme.panel_border_px, 4.0);
        assert!(theme.panel_border.is_some());
        assert_eq!(theme.align, Align::Right);
        assert_eq!(theme.anchor, 0.3);
        assert_eq!(theme.translation_px, 40.0 * 0.55);
        assert!((theme.glow - 0.4).abs() < f32::EPSILON);
    }

    /// Translation and romanisation: size in pixels, then strength.
    fn parts_of(theme: &Theme) -> [(f32, f32); 2] {
        [
            (theme.translation_px, theme.translation_opacity),
            (theme.romanization_px, theme.romanization_opacity),
        ]
    }

    fn assert_parts(theme: &Theme, expected: [(f32, f32); 2], what: &str) {
        for (part, wanted) in parts_of(theme).into_iter().zip(expected) {
            let same = (part.0 - wanted.0).abs() < 0.01 && (part.1 - wanted.1).abs() < 0.001;
            assert!(same, "{what}: {part:?} instead of {wanted:?}");
        }
    }

    #[test]
    fn a_package_without_parts_keeps_the_proportions_of_the_built_in_look() {
        let style = Style::from_json(r#"{"version":1,"text":{"size_px":112}}"#).unwrap();
        // 56, 32 and 24 px are the built-in sizes; this text is twice as large.
        let expected = [(64.0, 1.0), (48.0, 0.6)];
        assert_parts(&style.to_theme(40.0), expected, "to_theme");
        // The package sizes these from its text, whatever the host set.
        let mut theme = Theme {
            font_px: 33.0,
            translation_px: 32.0,
            romanization_px: 5.0,
            ..Theme::default()
        };
        style.apply_to(&mut theme);
        assert_parts(&theme, expected, "apply_to");
        // Without a text size of its own it follows the size the host uses.
        let style = Style::from_json(r#"{"version":1}"#).unwrap();
        assert_parts(&style.to_theme(28.0), [(16.0, 1.0), (12.0, 0.6)], "28 px");
    }

    #[test]
    fn parts_set_their_size_and_their_strength() {
        let style = |parts: &str| {
            let package = format!(r#"{{"version":1,"text":{{"size_px":100}},"parts":{parts}}}"#);
            Style::from_json(&package).unwrap().to_theme(40.0)
        };
        let theme = style(
            r#"{"translation":{"size_pct":52,"opacity":0.62},
                "romanization":{"size_pct":34,"opacity":0.45}}"#,
        );
        assert_parts(&theme, [(52.0, 0.62), (34.0, 0.45)], "all of it");
        // What is left out keeps its default, one field at a time.
        let theme = style(r#"{"translation":{"opacity":0.5},"romanization":{"size_pct":20}}"#);
        let translation = 100.0 * 32.0 / 56.0;
        assert_parts(&theme, [(translation, 0.5), (20.0, 0.6)], "half of it");
        // The parser clamps a percent outside its range before it reaches the layout.
        let theme = style(
            r#"{"translation":{"size_pct":-5,"opacity":7},
                "romanization":{"size_pct":90000,"opacity":-1}}"#,
        );
        assert_parts(&theme, [(0.0, 1.0), (400.0, 0.0)], "nonsense");
    }

    #[test]
    fn no_shipped_package_draws_its_translation_as_large_as_the_line() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../styles");
        let mut seen = 0;
        for entry in std::fs::read_dir(root).unwrap().flatten() {
            let manifest = entry.path().join("style.json");
            if !manifest.is_file() {
                continue;
            }
            let theme = Style::from_path(&manifest).unwrap().to_theme(56.0);
            let [(translation, _), (romanization, _)] = parts_of(&theme);
            let what = entry.path();
            assert!(translation <= theme.font_px * 0.7, "{what:?}: {theme:?}");
            assert!(translation >= theme.font_px * 0.4, "{what:?}: {theme:?}");
            assert!(romanization < translation, "{what:?}: {theme:?}");
            seen += 1;
        }
        assert!(
            seen >= 15,
            "expected at least 15 shipped styles, found {seen}"
        );
    }

    #[test]
    fn a_missing_size_falls_back_to_the_caller() {
        let style = Style::from_json(r#"{"version":1}"#).unwrap();
        assert_eq!(style.to_theme(72.0).font_px, 72.0);
    }

    #[test]
    fn a_package_can_say_which_frame_its_pictures_are_sized_for() {
        let read = |layout: &str| {
            let package = format!(r#"{{"version":1,"layout":{layout}}}"#);
            let style = Style::from_json(&package).unwrap();
            (style.to_theme(56.0).decorations_frame_px, style.warnings)
        };
        let none = Vec::<String>::new();
        assert_eq!(
            read(r#"{"frame_px":[1200,300]}"#),
            (Some((1200.0, 300.0)), none.clone())
        );
        assert_eq!(read("{}"), (None, none));
        let below = "layout.frame_px needs a width and a height above 0";
        assert_eq!(
            read(r#"{"frame_px":[1200,0]}"#),
            (None, vec![below.to_string()])
        );
        let one = "layout.frame_px is not a list of two, each a number";
        assert_eq!(
            read(r#"{"frame_px":[1200]}"#),
            (None, vec![one.to_string()])
        );
    }

    #[test]
    fn vertical_settings_do_not_switch_a_package_to_vertical_writing() {
        let style = Style::from_json(
            r#"{"layout":{"vertical":{
            "frame_px":[500,600],"margin_pct":15,"lines_ahead":1,"fit_flights":true
        }}}"#,
        )
        .unwrap();
        assert!(style.warnings.is_empty());
        let theme = style.to_theme(52.0);
        assert_eq!(theme.writing_mode, WritingMode::Horizontal);
        let vertical = theme.vertical.unwrap();
        assert_eq!(vertical.frame_px, Some((500.0, 600.0)));
        assert_eq!(vertical.margin_pct, Some(15.0));
        assert_eq!(vertical.lines_ahead, Some(1));
        assert!(vertical.fit_flights);
    }

    #[test]
    fn a_package_can_ask_for_vertical_cjk_writing() {
        let read = |layout: &str| {
            let package = format!(r#"{{"version":1,"layout":{layout}}}"#);
            let style = Style::from_json(&package).unwrap();
            (style.to_theme(56.0).writing_mode, style.warnings)
        };
        assert_eq!(read("{}"), (WritingMode::Horizontal, vec![]));
        assert_eq!(
            read(r#"{"writing_mode":"horizontal"}"#),
            (WritingMode::Horizontal, vec![])
        );
        assert_eq!(
            read(r#"{"writing_mode":"vertical"}"#),
            (WritingMode::Vertical, vec![])
        );
        // CSS names are accepted as aliases.
        assert_eq!(
            read(r#"{"writing_mode":"vertical-rl"}"#),
            (WritingMode::Vertical, vec![])
        );
        assert_eq!(
            read(r#"{"writing_mode":"horizontal-tb"}"#),
            (WritingMode::Horizontal, vec![])
        );
        assert_eq!(
            read(r#"{"writing_mode":"diagonal"}"#),
            (
                WritingMode::Horizontal,
                vec![r#"layout.writing_mode "diagonal" is not horizontal or vertical"#.to_string()]
            )
        );
        assert_eq!(
            read(r#"{"writing_mode":1}"#),
            (
                WritingMode::Horizontal,
                vec!["layout.writing_mode is not a text".to_string()]
            )
        );

        // The layout is the package's, whatever the host preferred before.
        let vertical =
            Style::from_json(r#"{"version":1,"layout":{"writing_mode":"vertical"}}"#).unwrap();
        let mut theme = Theme::default();
        vertical.apply_to(&mut theme);
        assert_eq!(theme.writing_mode, WritingMode::Vertical);
        let horizontal = Style::from_json(r#"{"version":1,"layout":{}}"#).unwrap();
        horizontal.apply_to(&mut theme);
        assert_eq!(theme.writing_mode, WritingMode::Horizontal);
    }

    #[test]
    fn a_future_schema_version_is_refused() {
        let err = Style::from_json(r#"{"version": 9}"#).unwrap_err();
        assert!(err.message.contains("schema version"));
    }

    #[test]
    fn broken_json_names_the_problem() {
        let err = Style::from_json("{").unwrap_err();
        assert!(err.message.contains("not valid JSON"));
    }

    /// What the author of this package is told, sorted.
    fn warnings(package: serde_json::Value) -> Vec<String> {
        let mut warnings = Style::from_json(&package.to_string()).unwrap().warnings;
        warnings.sort();
        warnings
    }

    #[test]
    fn unknown_keys_become_warnings_wherever_they_are() {
        let package = serde_json::json!({
            "version": 1,
            "colours": "nope",
            "palette": { "sungg": "#FFFFFF" },
            "text": { "shadow": { "distance": 2 }, "outline": { "width": 2 } },
            "panel": { "border": { "width": 2 } },
            "parts": { "main": {}, "translation": { "size": 50 } },
            "overrides": [{ "line": 0 }, { "line": 1, "colour": "#FFFFFF" }],
            "decorations": [{ "image": "a.png", "scale": 2 }],
            "effects": { "wipe": {}, "emit": { "sprite": "a.png", "blend": "additive" } },
        });
        assert_eq!(
            warnings(package),
            [
                r#"unknown key "colours""#,
                r#"unknown key "decorations[0].scale""#,
                r#"unknown key "effects.emit.blend""#,
                r#"unknown key "effects.wipe""#,
                r#"unknown key "overrides[1].colour""#,
                r#"unknown key "palette.sungg""#,
                r#"unknown key "panel.border.width""#,
                r#"unknown key "parts.main""#,
                r#"unknown key "parts.translation.size""#,
                r#"unknown key "text.outline.width""#,
                r#"unknown key "text.shadow.distance""#,
            ]
        );
    }

    #[test]
    fn a_value_of_the_wrong_kind_is_reported() {
        let package = serde_json::json!({
            "version": 1,
            "name": 5,
            "palette": { "sung": ["#FFFFFF", "red"], "unsung": "#FFF" },
            "text": { "size_px": "46", "bold": "yes", "glow": 1e99, "shadow": 2, "outline": true },
            "panel": { "border": { "px": 2 } },
            "layout": { "lines_ahead": 1.5, "align": "middle" },
            "overrides": ["all", { "line": -1 }],
            "decorations": [{ "image": "a.png", "offset_px": [1], "layer": "above" }],
            "effects": {
                "line_in": "fade",
                "emit": {
                    "sprite": "a.png", "trigger": "word", "lifetime_ms": [1, 2.5],
                    "velocity_px_s": [[0, 1], 2], "opacity": [0.9, 0.0],
                },
            },
        });
        assert_eq!(
            warnings(package),
            [
                r#"a decoration's layer "above" is not under-text or over-text"#,
                "an override has no line index",
                "decorations[0].offset_px is not a list of two, each a number",
                "effects.emit.lifetime_ms is not a list of two, each a whole number",
                "effects.emit.opacity is not a number",
                r#"effects.emit.trigger "word" is not drawn; using line-start"#,
                "effects.emit.velocity_px_s is not a list of two, each a list of two, each a number",
                "effects.line_in is not an object",
                r#"layout.align "middle" is not left, center or right"#,
                "layout.lines_ahead is not a whole number",
                "name is not a text",
                "overrides[0] is not an object",
                "overrides[1].line is not a whole number",
                "palette.sung is not a colour or a list of colours",
                "palette.unsung is not a colour",
                "panel.border has no colour",
                "text.bold is not true or false",
                "text.glow is not a number",
                "text.outline is not an object",
                "text.shadow is not true, false or an object",
                "text.size_px is not a number",
            ]
        );
        // `null` is a way to leave something out.
        let nothing = serde_json::json!({ "version": 1, "name": null, "text": { "bold": null } });
        assert!(warnings(nothing).is_empty());
    }

    #[test]
    fn transform_and_audio_settings_reach_the_theme() {
        let style = Style::from_json(
            r#"{"text":{"beat_glow":0.4},"decorations":[{
            "image":"chime.png","size_px":[40,60],"offset_px":[0,12],
            "transform":{"pivot":[0.5,0],"spin_rpm":30,"swing_deg":5,
                "float_px":10,"period_ms":2000,"pulse":0.05,
                "audio":{"band":"bass","scale":0.2,"brightness":0.4}}
        }]}"#,
        )
        .unwrap();
        assert!(style.warnings.is_empty());
        let theme = style.to_theme(50.0);
        assert_eq!(theme.beat_glow, 0.4);
        let motion = theme.decorations[0].motion.unwrap();
        assert_eq!(motion.band, Some(lyra_scene::AudioBand::Bass));
        assert_eq!(motion.pivot, (0.5, 0.0));
        assert_eq!(motion.period_ms, 2000);
        assert_eq!(motion.audio_brightness, 0.4);
        let invalid = Style::from_json(
            r#"{"decorations":[{"image":"a.png",
            "transform":{"audio":{"band":"typo"}}}]}"#,
        )
        .unwrap();
        assert_eq!(invalid.warnings.len(), 1);
    }

    #[test]
    fn a_flight_requires_a_period_at_least_as_long_as_the_duration() {
        let parse = |period: u32| {
            let json = serde_json::json!({
                "decorations": [{
                    "image": "meteor.png",
                    "animation": { "kind": "flight", "travel_px": [-200, 40],
                        "duration_ms": 1000, "period_ms": period }
                }]
            });
            Style::from_json(&json.to_string()).unwrap()
        };
        let valid = parse(4000);
        assert!(valid.warnings.is_empty());
        let flight = valid.to_theme(54.0).decorations[0].flight.unwrap();
        assert_eq!(flight.travel_px, (-200.0, 40.0));
        assert_eq!(flight.delay_ms, 0);
        let invalid = parse(500);
        assert!(invalid.decorations[0].flight.is_none());
        assert_eq!(invalid.warnings.len(), 1);
    }

    #[test]
    fn what_has_no_effect_yet_is_reported() {
        let package = serde_json::json!({
            "version": 1,
            "palette": { "accent": "#FFFFFF" },
            "text": { "letter_spacing_px": 1 },
            "panel": { "padding": { "x": 28, "y": 18 } },
            "layout": { "max_width_pct": 90, "overflow": "shrink", "fade_range_px": {} },
            "parts": { "interlude": { "size_pct": 40 }, "bottom_line": {} },
            "decorations": [{ "image": "a.png", "animation": { "kind": "sway" } }],
            "behaviour": { "offset_ms": 0 },
            "filters": { "opacity": 1 },
        });
        let warnings = warnings(package);
        assert_eq!(warnings.len(), 11, "{warnings:?}");
        assert!(warnings.iter().all(|text| {
            text.contains(" is not drawn yet")
                || text.contains(" is not applied yet")
                || text == "behaviour is handled by the host, not the renderer"
        }));
    }

    #[test]
    fn everything_a_package_can_say_is_known() {
        let package = serde_json::json!({
            "version": 1,
            "name": "All of it",
            "palette": {
                "sung": ["#FFFFFF", "#FFFFFF80"], "unsung": "#FFFFFF", "idle": "#FFFFFF",
                "translation": "#FFFFFF",
            },
            "text": {
                "family": "Yu Mincho", "fallback_family": "Microsoft YaHei", "size_px": 40,
                "bold": true, "italic": false, "glow": 0.5, "gradient": ["#FFFFFF", "#000000"],
                "shadow": { "dx": 1, "dy": 2, "blur": 3, "color": "#000000" },
                "outline": { "px": 2, "color": "#000000" },
            },
            "panel": {
                "fill": "#000000", "radius_px": 8, "border": { "px": 1, "color": "#FFFFFF" },
            },
            "layout": {
                "lines_ahead": 1, "anchor": 0.5, "margin_px": 40, "align": "center",
                "frame_px": [1200, 300],
            },
            "parts": {
                "translation": { "size_pct": 55, "opacity": 0.85 },
                "romanization": { "size_pct": 45, "opacity": 0.6 },
            },
            "overrides": [{ "line": 0, "sung": "#FFFFFF", "unsung": "#000000", "size_px": 50 }],
            "decorations": [{
                "image": "a.png", "anchor": "panel.top", "offset_px": [0, -1.5],
                "size_px": [10, 20], "layer": "under-text", "opacity": 0.5,
            }],
            "effects": {
                "emphasis": {
                    "kind": "travelling", "scale": 2.0, "neighbour_scale": 0.5,
                    "neighbour_opacity": 0.3,
                },
                "interlude": { "kind": "dots", "count": 3, "period_ms": 900 },
                "line_in": { "kind": "fade-slide", "ms": 220, "from_px": 12 },
                "line_out": { "kind": "fade", "ms": 160 },
                "emit": {
                    "sprite": "a.png", "trigger": "line-start", "count": 24,
                    "lifetime_ms": [600, 1400], "velocity_px_s": [[-40, 40], [-140, -40]],
                    "gravity_px_s2": 60, "size_px": [3, 9], "opacity": 0.9,
                },
            },
        });
        assert_eq!(warnings(package), Vec::<String>::new());
    }

    fn temp_package(label: &str) -> std::path::PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/style-tests")
            .join(format!("check-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn images_outside_the_package_are_dropped() {
        for image in [
            "../vine.png",
            "art/../../vine.png",
            "..\\vine.png",
            ".. /vine.png",
            "/Windows/Web/a.png",
            "C:/Windows/Web/a.png",
            "C:a.png",
            "//server/share/a.png",
            "\\\\server\\share\\a.png",
            "\\\\?\\C:\\a.png",
            "vine.png:hidden",
            "",
        ] {
            let package = serde_json::json!({
                "version": 1,
                "decorations": [
                    { "image": image, "anchor": "panel.top-left" },
                    { "image": "vine.png", "anchor": "panel.top-right" },
                ],
                "effects": { "emit": { "sprite": image } },
            });
            let style = Style::from_json(&package.to_string()).unwrap();
            assert_eq!(style.image_files(), ["vine.png"], "{image:?}");
            assert_eq!(style.emit, None, "{image:?}");
            assert_eq!(style.emit_slot(), None, "{image:?}");
            assert_eq!(style.warnings.len(), 2, "{image:?}: {:?}", style.warnings);

            // The decoration that is left draws its own file.
            let theme = style.to_theme(56.0);
            assert_eq!(theme.decorations.len(), 1);
            assert_eq!(theme.decorations[0].image, 0);
        }
    }

    #[test]
    fn images_in_a_subfolder_are_kept() {
        let package = r#"{"version":1,
            "decorations":[{"image":"art/vine..1.png","anchor":"panel.top-left"}],
            "effects":{"emit":{"sprite":"./petal.png"}}}"#;
        let style = Style::from_json(package).unwrap();
        assert_eq!(style.image_files(), ["art/vine..1.png", "./petal.png"]);
        assert!(style.emit.is_some());
        assert!(style.warnings.is_empty(), "{:?}", style.warnings);
    }

    #[test]
    fn a_missing_image_is_an_error() {
        let dir = temp_package("missing");
        std::fs::write(
            dir.join("style.json"),
            r#"{"version":1,"decorations":[{"image":"rose.png","anchor":"panel.top-left"}]}"#,
        )
        .unwrap();
        let style = Style::from_path(dir.join("style.json")).unwrap();
        let issues = style.check(&dir);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].severity, Severity::Error);
        assert!(issues[0].message.contains("missing"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_anchor_is_an_error() {
        let dir = temp_package("anchor");
        let png = crate::tests::tiny_png();
        std::fs::write(dir.join("rose.png"), png).unwrap();
        std::fs::write(
            dir.join("style.json"),
            r#"{"version":1,"decorations":[{"image":"rose.png","anchor":"banana.middle"}]}"#,
        )
        .unwrap();
        let style = Style::from_path(dir.join("style.json")).unwrap();
        let issues = style.check(&dir);
        assert!(
            issues
                .iter()
                .any(|issue| issue.severity == Severity::Error && issue.message.contains("anchor")),
            "{issues:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_shipped_package_validates_cleanly() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../styles");
        let Ok(entries) = std::fs::read_dir(&root) else {
            return;
        };
        for entry in entries.flatten() {
            let manifest = entry.path().join("style.json");
            if !manifest.is_file() {
                continue;
            }
            let style = Style::from_path(&manifest).unwrap();
            let issues = style.check(entry.path());
            let errors: Vec<&Issue> = issues
                .iter()
                .filter(|issue| issue.severity == Severity::Error)
                .collect();
            assert!(errors.is_empty(), "{}: {errors:?}", entry.path().display());
        }
    }

    /// A 1×1 transparent PNG, for tests that only need a file to exist.
    fn tiny_png() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ]
    }
    #[test]
    fn every_shipped_package_parses() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../styles");
        let Ok(entries) = std::fs::read_dir(&root) else {
            eprintln!("no styles directory, skipping");
            return;
        };
        let mut seen = 0;
        for entry in entries.flatten() {
            let path = entry.path().join("style.json");
            if !path.is_file() {
                continue;
            }
            let style =
                Style::from_path(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
            assert!(!style.name.is_empty(), "{} has no name", path.display());
            // Authors copy the shipped packages, so each one parses without warnings.
            assert_eq!(style.warnings, [""; 0], "{}", path.display());
            seen += 1;
        }
        assert!(seen >= 4, "expected the shipped packages, saw {seen}");
    }
}
