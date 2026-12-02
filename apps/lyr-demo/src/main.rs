//! Render one lyric frame to a PNG.
//!
//! ```text
//! lyr-demo <lyrics-file> [--at MS] [--out frame.png] [--width 1280] [--height 720] [--font PATH]
//! ```
//!
//! This is the visual inspection tool: it builds the same scene the overlay
//! would, rasterises it with the same code, and writes the result. It is also
//! the cheapest way to see a regression, since the output can be diffed.

use std::process::ExitCode;

use lyr_clock::MediaClock;
use lyr_render::{FontSource, Renderer};
use lyr_scene::{Align, Builder, Color, Shadow, Theme};

struct Args {
    path: Option<String>,
    at: i64,
    out: String,
    width: u32,
    height: u32,
    font: Option<String>,
    font_family: Option<String>,
    font_bold: bool,
    font_italic: bool,
    font_px: Option<f32>,
    sung: Option<String>,
    unsung: Option<String>,
    idle: Option<String>,
    window: bool,
    seconds: Option<u64>,
    follow: bool,
    backdrop: String,
    shadow: String,
    cache: Option<String>,
    library: Option<String>,
    art: Option<String>,
    notice: Option<String>,
    bench: Option<u32>,
    monitor: u32,
    accent: bool,
    feather: Option<f32>,
    glow: Option<f32>,
    spectrum: Option<String>,
    spectrum_style: i64,
    style: Option<String>,
    frame: Option<String>,
    frame_at: u64,
    no_translations: bool,
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(Some(args)) => args,
        Ok(None) => return ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };

    if let Some(path) = &args.spectrum {
        return match write_spectrum(path, args.width, args.height, args.spectrum_style) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(1)
            }
        };
    }

    let auto = args.path.is_none();
    if auto && !(args.window && args.follow) {
        eprintln!("error: a lyrics file is required unless --window --follow is used");
        return ExitCode::from(2);
    }
    let lyrics = match &args.path {
        Some(path) => {
            let text = match std::fs::read_to_string(path) {
                Ok(text) => text,
                Err(err) => {
                    eprintln!("error: cannot read {path}: {err}");
                    return ExitCode::from(1);
                }
            };
            let options = lyr_parse::ParseOptions {
                merge_translations: !args.no_translations,
            };
            match lyr_parse::parse_with_options(&text, lyr_parse::detect(&text), options) {
                Ok(lyrics) => lyrics,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            }
        }
        // Auto mode starts with nothing and fills in per track.
        None => lyr_parse::Lyrics::new(),
    };

    // A style may name the family and weight, so read it before the font is
    // built; the explicit flags still win.
    let style_json = match &args.style {
        Some(path) => match std::fs::read_to_string(path)
            .map_err(|err| format!("cannot read style {path}: {err}"))
            .and_then(|text| {
                serde_json::from_str::<serde_json::Value>(&text)
                    .map_err(|err| format!("{path} is not valid JSON: {err}"))
            }) {
            Ok(value) => Some(value),
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::from(1);
            }
        },
        None => None,
    };
    let style_family = style_json
        .as_ref()
        .and_then(|style| style.get("text"))
        .and_then(|text| text.get("family"))
        .and_then(|family| family.as_str())
        .map(str::to_string);
    let style_bold = style_json
        .as_ref()
        .and_then(|style| style.get("text"))
        .and_then(|text| text.get("bold"))
        .and_then(|bold| bold.as_bool())
        .unwrap_or(false);

    let source = match (
        &args.font,
        args.font_family.as_ref().or(style_family.as_ref()),
    ) {
        (Some(path), _) => FontSource::new(path),
        (None, Some(family)) => {
            match FontSource::styled(family, args.font_bold || style_bold, args.font_italic) {
                Some(source) => source,
                None => {
                    eprintln!("error: no font family {family:?} on this machine");
                    return ExitCode::from(1);
                }
            }
        }
        (None, None) => match FontSource::system() {
            Some(source) => source,
            None => {
                eprintln!("error: no system font found, pass --font or --font-family");
                return ExitCode::from(1);
            }
        },
    };

    let mut renderer = match Renderer::new(args.width, args.height, &source) {
        Ok(renderer) => renderer,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(1);
        }
    };

    let theme = if args.window {
        Theme {
            font_px: (args.height as f32 * 0.11).clamp(28.0, 120.0),
            backdrop: None,
            align: Align::Center,
            ..Theme::default()
        }
    } else {
        // A default dark panel would hide the artwork, so the panel only
        // appears when the caller asked for one explicitly.
        let panel = match args.backdrop.as_str() {
            "light" => Color::rgb(0.94, 0.95, 0.97),
            "none" => Color::TRANSPARENT,
            _ if args.art.is_some() => Color::TRANSPARENT,
            _ => Color::rgba(0.035, 0.045, 0.075, 0.94),
        };
        Theme {
            font_px: (args.height as f32 * 0.078).clamp(24.0, 96.0),
            backdrop: Some(panel),
            align: Align::Center,
            shadow: if args.shadow == "none" {
                None
            } else {
                Some(Shadow::default())
            },
            ..Theme::default()
        }
    };

    let mut theme = theme;
    if let Some(style) = &style_json {
        match apply_style(&mut theme, style) {
            Ok(warnings) => {
                for warning in warnings {
                    eprintln!("style: {warning}");
                }
            }
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::from(1);
            }
        }
    }
    if let Some(px) = args.font_px {
        theme.font_px = px.clamp(8.0, 400.0);
    }
    for (value, target) in [
        (&args.sung, &mut theme.sung),
        (&args.unsung, &mut theme.unsung),
        (&args.idle, &mut theme.idle),
    ] {
        if let Some(text) = value {
            match parse_hex_color(text) {
                Some(color) => *target = color,
                None => {
                    eprintln!("error: {text:?} is not a 0xRRGGBB or #RRGGBB colour");
                    return ExitCode::from(1);
                }
            }
        }
    }
    if let Some(feather) = args.feather {
        theme.wipe_feather = feather.clamp(0.0, 4.0);
    }
    if let Some(glow) = args.glow {
        theme.glow = glow.clamp(0.0, 1.0);
    }

    if args.window {
        return match run_window(
            lyrics,
            &source,
            RunOptions {
                width: args.width,
                height: args.height,
                theme,
                seconds: args.seconds,
                follow: args.follow,
                auto,
                cache_dir: args.cache.as_deref(),
                library_dir: args.library.as_deref(),
                art: args.art.as_deref(),
                monitor: args.monitor,
                accent: args.accent,
                frame: args.frame.as_deref(),
                frame_at: args.frame_at,
            },
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(1)
            }
        };
    }

    if let Some(path) = &args.art {
        match std::fs::read(path) {
            Ok(bytes) => {
                if !renderer.set_artwork(Some(&bytes)) {
                    eprintln!("error: cannot decode artwork {path}");
                }
            }
            Err(err) => eprintln!("error: cannot read artwork {path}: {err}"),
        }
    }

    if args.accent {
        if let Some(colour) = renderer.accent() {
            theme.sung = colour;
        }
    }

    if let Some(frames) = args.bench {
        let metrics = renderer.metrics();
        let builder = Builder::new(&lyrics, &theme, &metrics, args.width, args.height)
            .with_notice(args.notice.as_deref());
        let mut cursor = lyrics.cursor();
        let mut samples = Vec::with_capacity(frames as usize);
        for frame in 0..frames {
            let t = args.at + (frame as i64) * 16;
            let start = std::time::Instant::now();
            let scene = builder.build(t, &mut cursor);
            renderer.render(&scene);
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mean: f64 = samples.iter().sum::<f64>() / samples.len() as f64;
        let p95 = samples[((samples.len() as f64 * 0.95) as usize).min(samples.len() - 1)];
        println!(
            "bench {}x{}: {:.2} ms mean, {:.2} ms p95, {:.2} ms max, {:.0} fps  ({})",
            args.width,
            args.height,
            mean,
            p95,
            samples[samples.len() - 1],
            1000.0 / mean,
            if renderer.has_artwork() {
                "artwork"
            } else {
                "no artwork"
            }
        );
        return ExitCode::SUCCESS;
    }

    let metrics = renderer.metrics();
    let builder = Builder::new(&lyrics, &theme, &metrics, args.width, args.height)
        .with_notice(args.notice.as_deref());
    let mut cursor = lyrics.cursor();
    let scene = builder.build(args.at, &mut cursor);
    renderer.render(&scene);

    let rgba = renderer.canvas().to_rgba();
    if let Err(err) = lyr_render::png::write_file(&args.out, args.width, args.height, &rgba) {
        eprintln!("error: cannot write {}: {err}", args.out);
        return ExitCode::from(1);
    }

    println!(
        "wrote {} ({}x{}, {} glyphs, line {:?})",
        args.out,
        args.width,
        args.height,
        scene.glyph_count(),
        scene.line_index
    );
    ExitCode::SUCCESS
}

/// `0xRRGGBB` or `#RRGGBB`.
/// Apply the parts of a style package the preview tool can honour.
///
/// The schema is the one in `docs/lyric-style-plan.md`. Fields the renderer
/// cannot draw yet - panels with borders, outlines, gradients, particles - are
/// reported once instead of being silently ignored, so a preview never claims
/// more than the engine does.
fn apply_style(theme: &mut Theme, style: &serde_json::Value) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();

    if let Some(palette) = style.get("palette") {
        for (key, target) in [
            ("sung", &mut theme.sung),
            ("unsung", &mut theme.unsung),
            ("idle", &mut theme.idle),
            ("translation", &mut theme.translation),
        ] {
            if let Some(value) = palette.get(key) {
                match style_color(value) {
                    Some(color) => *target = color,
                    None => warnings.push(format!("palette.{key} is not a colour")),
                }
                if value.is_array() {
                    warnings.push(format!(
                        "palette.{key}: gradients are not drawn yet; using the first stop"
                    ));
                }
            }
        }
    }

    if let Some(text) = style.get("text") {
        if let Some(px) = text.get("size_px").and_then(|v| v.as_f64()) {
            theme.font_px = (px as f32).clamp(8.0, 400.0);
        }
        if let Some(glow) = text.get("glow").and_then(|v| v.as_f64()) {
            theme.glow = (glow as f32).clamp(0.0, 1.0);
        }
        match text.get("shadow") {
            Some(serde_json::Value::Bool(false)) => theme.shadow = None,
            Some(serde_json::Value::Object(shadow)) => {
                let mut out = Shadow::default();
                if let Some(dx) = shadow.get("dx").and_then(|v| v.as_f64()) {
                    out.dx = dx as f32;
                }
                if let Some(dy) = shadow.get("dy").and_then(|v| v.as_f64()) {
                    out.dy = dy as f32;
                }
                if let Some(blur) = shadow.get("blur").and_then(|v| v.as_f64()) {
                    out.blur_px = blur as f32;
                }
                if let Some(color) = shadow.get("color").and_then(style_color) {
                    out.color = color;
                }
                theme.shadow = Some(out);
            }
            _ => {}
        }
        if text.get("outline").is_some() {
            warnings.push("text.outline: the renderer has a glow, not a stroke; ignored".into());
        }
        if text.get("gradient").is_some() {
            warnings.push("text.gradient: not drawn yet; ignored".into());
        }
    }

    if let Some(panel) = style.get("panel") {
        if let Some(fill) = panel.get("fill").and_then(style_color) {
            theme.backdrop = Some(fill);
        }
        if let Some(radius) = panel.get("radius_px").and_then(|v| v.as_f64()) {
            theme.panel_radius = (radius as f32).max(0.0);
        }
        if let Some(border) = panel.get("border") {
            if let Some(px) = border.get("px").and_then(|v| v.as_f64()) {
                theme.panel_border_px = (px as f32).max(0.0);
            }
            if let Some(color) = border.get("color").and_then(style_color) {
                if color.a > 0.0 && theme.panel_border_px > 0.0 {
                    theme.panel_border = Some(color);
                }
            }
        }
    }

    if let Some(layout) = style.get("layout") {
        if let Some(anchor) = layout.get("anchor").and_then(|v| v.as_f64()) {
            theme.anchor = (anchor as f32).clamp(0.0, 1.0);
        }
        if let Some(margin) = layout.get("margin_px").and_then(|v| v.as_f64()) {
            theme.margin_px = (margin as f32).max(0.0);
        }
        if let Some(ahead) = layout.get("lines_ahead").and_then(|v| v.as_u64()) {
            theme.lines_ahead = (ahead as usize).min(8);
        }
        if let Some(align) = layout.get("align").and_then(|v| v.as_str()) {
            theme.align = match align {
                "left" => Align::Left,
                "right" => Align::Right,
                "center" => Align::Center,
                other => {
                    warnings.push(format!(
                        "layout.align {other:?} is not left, center or right"
                    ));
                    theme.align
                }
            };
        }
    }

    if let Some(parts) = style.get("parts") {
        if let Some(ratio) = parts
            .get("translation")
            .and_then(|p| p.get("size_pct"))
            .and_then(|v| v.as_f64())
        {
            theme.translation_px = theme.font_px * (ratio as f32 / 100.0);
        }
    }

    if let Some(effects) = style.get("effects") {
        if let Some(emphasis) = effects.get("emphasis").and_then(|e| e.get("kind")) {
            if emphasis.as_str() != Some("none") {
                warnings
                    .push("effects.emphasis: travelling emphasis is not drawn yet; ignored".into());
            }
        }
        if effects.get("emit").is_some() {
            warnings.push("effects.emit: particles are not drawn yet; ignored".into());
        }
    }

    Ok(warnings)
}

/// A colour field: `"#RRGGBB"`, `"#RRGGBBAA"`, or an array whose first stop wins.
fn style_color(value: &serde_json::Value) -> Option<Color> {
    if let Some(array) = value.as_array() {
        return array.first().and_then(style_color);
    }
    let text = value.as_str()?;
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
fn parse_hex_color(text: &str) -> Option<Color> {
    let hex = text.trim().trim_start_matches("0x").trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some(Color::rgb(
        ((value >> 16) & 0xFF) as f32 / 255.0,
        ((value >> 8) & 0xFF) as f32 / 255.0,
        (value & 0xFF) as f32 / 255.0,
    ))
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut args = std::env::args().skip(1).peekable();
    // The lyric file is optional: `--window --follow` resolves lyrics per track.
    let path = match args.peek() {
        Some(first) if !first.starts_with('-') => Some(args.next().unwrap()),
        Some(first) if first == "--help" || first == "-h" => {
            println!("usage: lyr-demo [lyrics-file] [--at MS] [--out PNG] [--width N] [--height N] [--font PATH]");
            println!();
            println!(
                "       [--art PATH] [--notice TEXT] [--backdrop light|dark|none] [--shadow none]"
            );
            println!("       [--window [--follow [--seconds N]]] [--cache DIR] [--library DIR] [--bench N]");
            println!();
            println!("without a file, --window --follow resolves lyrics for the playing track");
            return Ok(None);
        }
        _ => None,
    };
    if path.is_none() && args.peek().is_none() {
        return Ok(None);
    }
    let mut out = Args {
        path,
        at: 0,
        out: "frame.png".to_string(),
        width: 1280,
        height: 720,
        font: None,
        font_family: None,
        font_bold: false,
        font_italic: false,
        font_px: None,
        sung: None,
        unsung: None,
        idle: None,
        window: false,
        seconds: None,
        follow: false,
        backdrop: "dark".to_string(),
        shadow: "on".to_string(),
        cache: None,
        library: None,
        art: None,
        notice: None,
        bench: None,
        monitor: 0,
        no_translations: false,
        accent: false,
        feather: None,
        glow: None,
        spectrum: None,
        spectrum_style: 0,
        style: None,
        frame: None,
        frame_at: 6,
    };
    let collected: Vec<String> = args.collect();
    let mut i = 0;
    while i < collected.len() {
        let value = || {
            collected
                .get(i + 1)
                .cloned()
                .ok_or_else(|| format!("{} needs a value", collected[i]))
        };
        match collected[i].as_str() {
            "--at" => {
                out.at = value()?.parse().map_err(|_| "bad --at value".to_string())?;
                i += 2;
            }
            "--out" => {
                out.out = value()?;
                i += 2;
            }
            "--width" => {
                out.width = value()?
                    .parse()
                    .map_err(|_| "bad --width value".to_string())?;
                i += 2;
            }
            "--height" => {
                out.height = value()?
                    .parse()
                    .map_err(|_| "bad --height value".to_string())?;
                i += 2;
            }
            "--font-family" => {
                out.font_family = Some(value()?);
                i += 2;
            }
            "--font-weight" => {
                out.font_bold = match value()?.to_ascii_lowercase().as_str() {
                    "bold" => true,
                    "normal" => false,
                    other => {
                        return Err(format!(
                            "--font-weight expects bold or normal, got {other:?}"
                        ))
                    }
                };
                i += 2;
            }
            "--font-style" => {
                out.font_italic = match value()?.to_ascii_lowercase().as_str() {
                    "italic" => true,
                    "normal" => false,
                    other => {
                        return Err(format!(
                            "--font-style expects italic or normal, got {other:?}"
                        ))
                    }
                };
                i += 2;
            }
            "--font-size" => {
                out.font_px = Some(
                    value()?
                        .parse::<f32>()
                        .map_err(|_| "--font-size needs a number".to_string())?,
                );
                i += 2;
            }
            "--sung" => {
                out.sung = Some(value()?);
                i += 2;
            }
            "--unsung" => {
                out.unsung = Some(value()?);
                i += 2;
            }
            "--idle" => {
                out.idle = Some(value()?);
                i += 2;
            }
            "--font" => {
                out.font = Some(value()?);
                i += 2;
            }
            "--window" => {
                out.window = true;
                i += 1;
            }
            "--follow" => {
                out.follow = true;
                i += 1;
            }
            "--backdrop" => {
                out.backdrop = value()?;
                i += 2;
            }
            "--shadow" => {
                out.shadow = value()?;
                i += 2;
            }
            "--frame" => {
                out.frame = Some(value()?);
                i += 2;
            }
            "--frame-at" => {
                out.frame_at = value()?
                    .parse()
                    .map_err(|_| "--frame-at needs seconds".to_string())?;
                i += 2;
            }
            "--style" => {
                out.style = Some(value()?);
                i += 2;
            }
            "--spectrum-style" => {
                out.spectrum_style = value()?
                    .parse()
                    .map_err(|_| "--spectrum-style wants a number")?;
                i += 2;
            }
            "--spectrum" => {
                out.spectrum = Some(value()?);
                i += 2;
            }
            "--glow" => {
                out.glow = Some(
                    value()?
                        .parse::<f32>()
                        .map_err(|_| "--glow needs a number".to_string())?,
                );
                i += 2;
            }
            "--feather" => {
                out.feather = Some(
                    value()?
                        .parse::<f32>()
                        .map_err(|_| "--feather needs a number".to_string())?,
                );
                i += 2;
            }
            "--accent" => {
                out.accent = true;
                i += 1;
            }
            "--no-translations" => {
                out.no_translations = true;
                i += 1;
            }
            "--monitor" => {
                out.monitor = value()?
                    .parse::<u32>()
                    .map_err(|_| "--monitor needs a number".to_string())?;
                i += 2;
            }
            "--bench" => {
                out.bench = Some(
                    value()?
                        .parse::<u32>()
                        .map_err(|_| "--bench needs a frame count".to_string())?,
                );
                i += 2;
            }
            "--notice" => {
                out.notice = Some(value()?);
                i += 2;
            }
            "--art" => {
                out.art = Some(value()?);
                i += 2;
            }
            "--cache" => {
                out.cache = Some(value()?);
                i += 2;
            }
            "--library" => {
                out.library = Some(value()?);
                i += 2;
            }
            "--seconds" => {
                out.seconds = Some(
                    value()?
                        .parse()
                        .map_err(|_| "bad --seconds value".to_string())?,
                );
                i += 2;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Some(out))
}

/// Live overlay: build, rasterise and present a frame roughly 60 times a second.
///
/// With `auto`, lyrics for the playing track are looked up on a worker thread so
/// a network round trip never stalls the frame.
#[cfg(windows)]
/// What the overlay should say while it has nothing to show.
#[derive(Clone, Copy, PartialEq)]
enum Lookup {
    Idle,
    Looking,
    Missing,
    Found,
}

impl Lookup {
    fn notice(self) -> Option<&'static str> {
        match self {
            Lookup::Idle => Some("waiting for a media session"),
            Lookup::Looking => Some("looking up lyrics"),
            Lookup::Missing => Some("no synced lyrics found"),
            Lookup::Found => None,
        }
    }
}

/// Everything the window run needs beyond the lyrics and the font.
struct RunOptions<'a> {
    width: u32,
    height: u32,
    theme: Theme,
    seconds: Option<u64>,
    follow: bool,
    auto: bool,
    cache_dir: Option<&'a str>,
    library_dir: Option<&'a str>,
    art: Option<&'a str>,
    monitor: u32,
    accent: bool,
    frame: Option<&'a str>,
    frame_at: u64,
}

fn run_window(
    mut lyrics: lyr_parse::Lyrics,
    source: &FontSource,
    options: RunOptions<'_>,
) -> Result<(), String> {
    let RunOptions {
        width,
        height,
        theme,
        seconds,
        follow,
        auto,
        cache_dir,
        library_dir,
        art,
        monitor,
        accent,
        frame,
        frame_at,
    } = options;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use lyr_render::window::Overlay;
    use lyr_resolve::{Resolver, TrackKey};
    use lyr_smtc::{age_us_from, filetime_now, Event, Watcher};

    let mut renderer = Renderer::new(width, height, source)?;

    if let Some(path) = art {
        match std::fs::read(path) {
            Ok(bytes) => {
                if !renderer.set_artwork(Some(&bytes)) {
                    eprintln!("error: cannot decode artwork {path}");
                }
            }
            Err(err) => eprintln!("error: cannot read artwork {path}: {err}"),
        }
    }
    let mut theme = theme;
    if accent {
        if let Some(colour) = renderer.accent() {
            theme.sung = colour;
        }
    }

    let overlay = Overlay::on_monitor(width, height, 0.55, monitor)?;
    let clock = MediaClock::new();
    let mut lookup = if follow { Lookup::Idle } else { Lookup::Found };

    // Live mode follows the system session; without it the overlay plays the file
    // from zero so the renderer can be inspected on its own.
    let watcher = if follow {
        let (watcher, events) = Watcher::start().map_err(|e| e.to_string())?;
        Some((watcher, events))
    } else {
        clock.seek_to(0);
        clock.set_paused(false);
        None
    };

    // Resolution runs off the render thread; the channel carries one lookup at a
    // time, which is all a track change needs.
    let (request_tx, request_rx) = mpsc::channel::<TrackKey>();
    let (result_tx, result_rx) = mpsc::channel::<Option<lyr_resolve::Resolved>>();
    if auto {
        let mut resolver = Resolver::new().with_network();
        if let Some(dir) = cache_dir {
            resolver = resolver.with_cache_dir(dir);
        }
        if let Some(dir) = library_dir {
            resolver = resolver.with_local_dir(dir);
        }
        match &resolver.cache_dir {
            Some(dir) => println!("lyric cache: {}", dir.display()),
            None => println!("lyric cache: disabled, no writable directory"),
        }
        std::thread::Builder::new()
            .name("lyr-resolve".into())
            .spawn(move || {
                while let Ok(key) = request_rx.recv() {
                    let found = match resolver.resolve(&key) {
                        Ok(found) => found,
                        Err(err) => {
                            eprintln!("{err}");
                            None
                        }
                    };
                    if result_tx.send(found).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }

    let metrics = renderer.metrics();
    let deadline = seconds.map(|s| Instant::now() + Duration::from_secs(s));
    let started = Instant::now();
    let mut cursor = lyrics.cursor();
    let mut last_key: Option<TrackKey> = None;

    println!(
        "overlay running{}, press Esc to stop",
        if follow {
            " (following the media session)"
        } else {
            ""
        }
    );
    loop {
        if !overlay.pump() {
            break;
        }
        if let Some(deadline) = deadline {
            if Instant::now() >= deadline {
                break;
            }
        }
        if let Some((_, events)) = &watcher {
            match events.recv_timeout(Duration::from_millis(0)) {
                Ok(Event::Session(info)) => {
                    let title = if info.title.is_empty() {
                        "(untitled)"
                    } else {
                        &info.title
                    };
                    println!("now playing: {title} / {}", info.artist);
                    if auto {
                        let key = TrackKey {
                            title: info.title.clone(),
                            artist: info.artist.clone(),
                            album: info.album.clone(),
                            duration_ms: info.duration_ms,
                        };
                        if last_key.as_ref() != Some(&key) {
                            last_key = Some(key.clone());
                            // The previous song's words must not stay on screen
                            // while the new track is looked up.
                            lyrics = lyr_parse::Lyrics::new();
                            cursor = lyrics.cursor();
                            lookup = if key.is_usable() {
                                Lookup::Looking
                            } else {
                                Lookup::Idle
                            };
                            if key.is_usable() {
                                println!("looking up lyrics for {} - {}", key.artist, key.title);
                                let _ = request_tx.send(key);
                            }
                        }
                    }
                }
                Ok(Event::Position {
                    position_ms,
                    updated_filetime,
                    playing,
                    rate,
                }) => {
                    let age_us = age_us_from(updated_filetime, filetime_now());
                    clock.observe_age(position_ms, age_us, playing, rate);
                }
                Ok(Event::Closed) => {
                    println!("session closed");
                    lookup = Lookup::Idle;
                }
                Ok(Event::Artwork { id, bytes }) => {
                    if !renderer.set_artwork(Some(&bytes)) {
                        eprintln!("artwork for {id} did not decode ({} bytes)", bytes.len());
                    }
                }
                Ok(Event::Error(message)) => eprintln!("watcher: {message}"),
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {}
            }
        }

        while let Ok(found) = result_rx.try_recv() {
            match found {
                Some(found) => {
                    println!(
                        "lyrics from {} ({} lines, {})",
                        found.source.as_str(),
                        found.lyrics.len(),
                        found.detail
                    );
                    if let Some(err) = &found.cache_error {
                        eprintln!("cache write failed: {err}");
                    }
                    lyrics = found.lyrics;
                    cursor = lyrics.cursor();
                    lookup = Lookup::Found;
                }
                None => {
                    println!("no synced lyrics found");
                    lookup = Lookup::Missing;
                }
            }
        }

        let t = clock.position_ms();
        let scene = {
            let builder =
                Builder::new(&lyrics, &theme, &metrics, width, height).with_notice(lookup.notice());
            builder.build(t, &mut cursor)
        };
        renderer.render(&scene);

        // A frame dump makes the live pipeline inspectable: the same scene the
        // window is showing, written once the lyrics have had time to arrive.
        if let Some(path) = frame {
            if started.elapsed() >= Duration::from_secs(frame_at) && lookup == Lookup::Found {
                let rgba = renderer.canvas().to_rgba();
                lyr_render::png::write_file(path, width, height, &rgba)
                    .map_err(|e| e.to_string())?;
                println!(
                    "wrote {path} at {:.1}s (line {:?})",
                    started.elapsed().as_secs_f32(),
                    scene.line_index
                );
                break;
            }
        }
        overlay.update(&renderer.canvas().pixels)?;
        std::thread::sleep(Duration::from_millis(16));
    }
    Ok(())
}

#[cfg(not(windows))]
fn run_window(
    _lyrics: lyr_parse::Lyrics,
    _source: &FontSource,
    _options: RunOptions<'_>,
) -> Result<(), String> {
    Err("window mode needs Windows".to_string())
}

/// Render the spectrum bars from a synthetic chord, so the drawing can be
/// inspected without OBS. The analyser is the same one the plugin runs.
fn write_spectrum(path: &str, width: u32, height: u32, style: i64) -> Result<(), String> {
    let mut analyzer = lyr_spectrum::Analyzer::new(48_000.0, 2048, 64);
    let mut samples = Vec::with_capacity(8192);
    // Pink-ish noise, so every band has something to show; a handful of sine
    // peaks would leave the top half of the display empty.
    let mut noise: u32 = 0x1234_5678;
    let mut smoothed = 0.0f32;
    for _ in 0..8192 {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let white = (noise >> 8) as f32 / 8_388_608.0 - 1.0;
        smoothed = smoothed * 0.86 + white * 0.14;
        samples.push(smoothed * 3.0);
    }
    analyzer.push(&samples, 1);
    analyzer.tick();

    let mut canvas = lyr_render::Canvas::new(width, height);
    let options = lyr_render::spectrum::Bars {
        style: lyr_render::spectrum::Style::from_index(style),
        ..lyr_render::spectrum::Bars::default()
    };
    // The history styles need a trail, so feed the analyser a few frames first;
    // a still frame of a waterfall would otherwise show a single row.
    let mut history = lyr_render::spectrum::History::new();
    for step in 0..options.history {
        let mut shifted = samples.clone();
        let shift = step * 97;
        let length = shifted.len();
        shifted.rotate_left(shift % length);
        analyzer.push(&shifted, 1);
        analyzer.tick();
        lyr_render::spectrum::draw(&mut canvas, analyzer.bands(), &options, &mut history);
    }
    let rgba = canvas.to_rgba();
    lyr_render::png::write_file(path, width, height, &rgba).map_err(|e| e.to_string())?;
    println!(
        "wrote {path} ({width}x{height}, {} bands)",
        analyzer.bands().len()
    );
    Ok(())
}
