//! Style packages: a JSON document plus images.
//!
//! A package is data, never code. This crate parses it into typed values,
//! reports what it cannot honour instead of failing silently, and converts the
//! supported subset into a [`lyra_scene::Theme`].

use std::fmt;
use std::path::Path;

use lyra_scene::{Align, Color, Emit, Outline, Shadow, Theme};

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

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextStyle {
    pub family: Option<String>,
    pub fallback_family: Option<String>,
    pub size_px: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    pub glow: Option<f32>,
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
    /// Not honoured yet: the builder wraps nothing.
    pub max_width_pct: f32,
}

impl Default for LayoutStyle {
    fn default() -> Self {
        Self {
            lines_ahead: 1,
            anchor: 0.62,
            margin_px: 80.0,
            align: Align::Center,
            max_width_pct: 100.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub size_pct: f32,
    pub opacity: f32,
}

impl Default for Part {
    fn default() -> Self {
        Self {
            size_pct: 100.0,
            opacity: 1.0,
        }
    }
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
    /// `under-text` or `over-text`.
    pub layer: DecorationLayer,
    pub opacity: f32,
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

    /// Read and parse a package from a `style.json` path.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, StyleError> {
        let path = path.as_ref();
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

        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "version"
                    | "name"
                    | "palette"
                    | "text"
                    | "panel"
                    | "layout"
                    | "parts"
                    | "overrides"
                    | "decorations"
                    | "effects"
                    | "behaviour"
                    | "filters"
            ) {
                warnings.push(format!("unknown key {key:?}"));
            }
        }

        let palette = parse_palette(object.get("palette"), &mut warnings)?;
        let text = parse_text(object.get("text"), &mut warnings)?;
        let panel = parse_panel(object.get("panel"), &mut warnings)?;
        let layout = parse_layout(object.get("layout"), &mut warnings)?;
        let parts = parse_parts(object.get("parts"), &mut warnings)?;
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
        let emit_sprite = object
            .get("effects")
            .and_then(|effects| effects.get("emit"))
            .and_then(|emit| emit.get("sprite"))
            .and_then(|sprite| sprite.as_str())
            .map(str::to_string);

        if object.get("filters").is_some() {
            warnings.push("filters are not applied yet".into());
        }
        if object.get("behaviour").is_some() {
            warnings.push("behaviour is handled by the host, not the renderer".into());
        }

        Ok(Self {
            name,
            palette,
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
    /// Only fields the package names are touched, so a host can start from its
    /// own base (options, window defaults) and let the package override it.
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
            })
            .collect();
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
        theme.translation_px = theme.font_px
            * self
                .parts
                .translation
                .as_ref()
                .map(|p| p.size_pct)
                .unwrap_or(100.0)
            / 100.0;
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
            if decoration.size_px.0 > MAX_IMAGE_SIDE as f32
                || decoration.size_px.1 > MAX_IMAGE_SIDE as f32
            {
                issues.push(Issue {
                    severity: Severity::Warning,
                    message: format!(
                        "{} is drawn at {:?}, larger than {MAX_IMAGE_SIDE} px",
                        decoration.image, decoration.size_px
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

fn number(value: &serde_json::Value) -> Option<f32> {
    value.as_f64().map(|v| v as f32)
}

fn parse_palette(
    value: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<Palette, StyleError> {
    let Some(value) = value else {
        return Ok(Palette::default());
    };
    let object = value
        .as_object()
        .ok_or_else(|| StyleError::new("palette must be an object"))?;
    let mut palette = Palette::default();

    if let Some(field) = object.get("sung") {
        match stops(field) {
            Some(colors) => palette.sung = colors,
            None => warnings.push("palette.sung is not a colour".into()),
        }
    }
    for (key, slot) in [
        ("unsung", &mut palette.unsung),
        ("idle", &mut palette.idle),
        ("translation", &mut palette.translation),
        ("accent", &mut palette.accent),
    ] {
        let Some(field) = object.get(key) else {
            continue;
        };
        match color(field) {
            Some(c) => *slot = Some(c),
            None => warnings.push(format!("palette.{key} is not a colour")),
        }
    }
    Ok(palette)
}
fn parse_text(
    value: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<TextStyle, StyleError> {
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
    if let Some(outline) = object.get("outline").and_then(|v| v.as_object()) {
        let px = outline.get("px").and_then(number).unwrap_or(2.0);
        let color = outline
            .get("color")
            .and_then(color)
            .unwrap_or(Color::rgb(1.0, 1.0, 1.0));
        if px > 0.0 {
            text.outline = Some(Outline { px, color });
        }
    }
    if let Some(gradient) = object.get("gradient") {
        match stops(gradient) {
            Some(colors) => text.gradient = colors,
            None => warnings.push("text.gradient is not a colour list".into()),
        }
    }
    Ok(text)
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
    let mut panel = PanelStyle::default();
    if let Some(fill) = object.get("fill") {
        match color(fill) {
            Some(c) => panel.fill = Some(c),
            None => warnings.push("panel.fill is not a colour".into()),
        }
    }
    panel.radius_px = object.get("radius_px").and_then(number).unwrap_or(0.0);
    if let Some(border) = object.get("border").and_then(|v| v.as_object()) {
        panel.border_px = border.get("px").and_then(number).unwrap_or(0.0);
        panel.border = border.get("color").and_then(color);
        if panel.border_px > 0.0 && panel.border.is_none() {
            warnings.push("panel.border has no usable colour".into());
        }
    }
    Ok(panel)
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
    if object.get("overflow").is_some() {
        warnings.push("layout.overflow is not applied yet; long lines clip".into());
    }
    if object.get("fade_range_px").is_some() {
        warnings.push("layout.fade_range_px is not applied yet".into());
    }
    Ok(layout)
}

fn parse_parts(
    value: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<Parts, StyleError> {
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
            size_pct: part.get("size_pct").and_then(number).unwrap_or(100.0),
            opacity: part.get("opacity").and_then(number).unwrap_or(1.0),
        })
    };
    parts.translation = read("translation");
    parts.romanization = read("romanization");
    parts.interlude = read("interlude");
    parts.bottom_line = read("bottom_line");

    if parts.interlude.is_some() {
        warnings.push("parts.interlude is not drawn yet".into());
    }
    if parts.bottom_line.is_some() {
        warnings.push("parts.bottom_line is not drawn yet".into());
    }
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
            warnings.push("an override is not an object".into());
            continue;
        };
        let Some(line) = object.get("line").and_then(|v| v.as_u64()) else {
            warnings.push("an override has no line index".into());
            continue;
        };
        let sung = object.get("sung").and_then(color);
        let unsung = object.get("unsung").and_then(color);
        if object.get("sung").is_some() && sung.is_none() {
            warnings.push(format!("override {line}: sung is not a colour"));
        }
        if object.get("unsung").is_some() && unsung.is_none() {
            warnings.push(format!("override {line}: unsung is not a colour"));
        }
        out.push(lyra_scene::LineStyle {
            line: line as usize,
            sung,
            unsung,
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
            warnings.push("a decoration is not an object".into());
            continue;
        };
        let Some(image) = object.get("image").and_then(|v| v.as_str()) else {
            warnings.push("a decoration has no image".into());
            continue;
        };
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
            _ => DecorationLayer::OverText,
        };
        let opacity = object.get("opacity").and_then(number).unwrap_or(1.0);
        out.push(Decoration {
            image: image.to_string(),
            anchor,
            offset_px,
            size_px,
            layer,
            opacity,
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
        assert_eq!(style.parts.translation.as_ref().unwrap().size_pct, 55.0);
        assert_eq!(style.decorations.len(), 1);
        assert_eq!(style.decorations[0].image, "rose.png");
        assert_eq!(style.decorations[0].offset_px, (18.0, -62.0));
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

    #[test]
    fn a_missing_size_falls_back_to_the_caller() {
        let style = Style::from_json(r#"{"version":1}"#).unwrap();
        assert_eq!(style.to_theme(72.0).font_px, 72.0);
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

    #[test]
    fn unknown_keys_become_warnings() {
        let style = Style::from_json(r#"{"version":1,"colours":"nope"}"#).unwrap();
        assert!(style.warnings.iter().any(|w| w.contains("unknown key")));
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
            seen += 1;
        }
        assert!(seen >= 4, "expected the shipped packages, saw {seen}");
    }
}
