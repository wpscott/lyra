//! Render one lyric frame to a PNG.
//!
//! ```text
//! lyra-demo <lyrics-file> [--at MS] [--out frame.png] [--width 1280] [--height 720] [--style PACKAGE]
//! ```
//!
//! This is the visual inspection tool: it builds the same scene the overlay
//! would, rasterises it with the same code, and writes the result. It is also
//! the cheapest way to see a regression, since the output can be diffed.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, UNIX_EPOCH};

use lyra_clock::MediaClock;
use lyra_parse::Lyrics;
use lyra_render::{FontSource, Renderer};
use lyra_scene::{Align, Builder, Color, Shadow, Theme, WritingMode};
use lyra_style::Style;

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
    writing_mode: Option<WritingMode>,
    watch: bool,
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
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(1)
        }
    }
}

fn run(args: &Args) -> Result<(), String> {
    if let Some(path) = &args.spectrum {
        return write_spectrum(path, args.width, args.height, args.spectrum_style);
    }

    let lyrics = match &args.path {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|err| format!("cannot read {path}: {err}"))?;
            let options = lyra_parse::ParseOptions {
                merge_translations: !args.no_translations,
            };
            lyra_parse::parse_with_options(&text, lyra_parse::detect(&text), options)
                .map_err(|err| err.to_string())?
        }
        // Auto mode starts with nothing and fills in per track.
        None => lyra_parse::Lyrics::new(),
    };

    let package = args.style.as_deref().map(Package::read).transpose()?;
    let style = package.as_ref().map(|package| &package.style);
    let mut renderer = Renderer::new(args.width, args.height, &font_for(args, style)?)?;
    if let Some(package) = &package {
        package.show_pictures(&mut renderer);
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
    let theme = theme_for(args, style, &renderer)?;

    if args.window {
        return run_window(args, style, lyrics, renderer, theme);
    }
    if let Some(frames) = args.bench {
        bench(args, frames, &lyrics, &mut renderer, &theme);
        return Ok(());
    }
    write_frame(args, &lyrics, &mut renderer, &theme)?;
    if let (true, Some(path)) = (args.watch, &args.style) {
        watch(args, path, &lyrics, &mut renderer);
    }
    Ok(())
}

/// The package that `--style` names, and the folder its pictures are in.
struct Package {
    style: Style,
    folder: PathBuf,
}

impl Package {
    /// The path is the package's folder or its `style.json`.
    fn read(path: &str) -> Result<Self, String> {
        let style = Style::from_path(path).map_err(|err| err.message)?;
        for warning in &style.warnings {
            eprintln!("style: {warning}");
        }
        Ok(Self {
            style,
            folder: package_folder(path),
        })
    }

    /// A package's decorations are files next to its style.json; the renderer
    /// resolves them by the index the style gave them.
    fn show_pictures(&self, renderer: &mut Renderer) {
        renderer.clear_sprites();
        for (index, image) in self.style.image_files().iter().enumerate() {
            let file = self.folder.join(image);
            match std::fs::read(&file) {
                Ok(bytes) => {
                    if !renderer.set_sprite(index, &bytes) {
                        eprintln!("style: {} did not decode", file.display());
                    }
                }
                Err(err) => eprintln!("style: cannot read {}: {err}", file.display()),
            }
        }
    }
}

fn package_folder(path: &str) -> PathBuf {
    let path = Path::new(path);
    match path.parent() {
        Some(parent) if !path.is_dir() => parent.to_path_buf(),
        _ => path.to_path_buf(),
    }
}

/// Changes when a file in the folder does.
fn stamp(folder: &Path) -> u64 {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    files.fold(0, |stamp: u64, entry| {
        let Ok(meta) = entry.metadata() else {
            return stamp;
        };
        let modified = meta.modified().ok();
        let age = modified.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        stamp.wrapping_add(age.unwrap_or_default().as_nanos() as u64 ^ meta.len())
    })
}

/// The font that the options or the package name. The options win.
fn font_for(args: &Args, style: Option<&Style>) -> Result<FontSource, String> {
    let text = style.map(|style| &style.text);
    let bold = args.font_bold || text.map_or(false, |text| text.bold);
    let italic = args.font_italic || text.map_or(false, |text| text.italic);
    let source = match (&args.font, &args.font_family) {
        (Some(path), _) => FontSource::new(path),
        (None, Some(family)) => FontSource::styled(family, bold, italic)
            .ok_or_else(|| format!("no font family {family:?} on this machine"))?,
        (None, None) => {
            // Like the overlay, a package whose family is missing is still drawn.
            let named = text.and_then(|text| text.family.as_deref());
            let named = named.and_then(|family| {
                let source = FontSource::styled(family, bold, italic);
                if source.is_none() {
                    eprintln!("style: no font family {family:?} on this machine");
                }
                source
            });
            named
                .or_else(|| FontSource::system_styled(bold, italic))
                .ok_or("no system font found, pass --font or --font-family")?
        }
    };
    Ok(source.with_fallback(text.and_then(|text| text.fallback_family.as_deref())))
}

/// How the words look: the demo's own defaults, then the package, and then the
/// single options, which win. The accent comes from the picture the renderer shows.
fn theme_for(args: &Args, style: Option<&Style>, renderer: &Renderer) -> Result<Theme, String> {
    let mut theme = if args.window {
        Theme {
            backdrop: None,
            align: Align::Center,
            ..Theme::sized((args.height as f32 * 0.11).clamp(28.0, 120.0))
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
            backdrop: Some(panel),
            align: Align::Center,
            shadow: if args.shadow == "none" {
                None
            } else {
                Some(Shadow::default())
            },
            ..Theme::sized((args.height as f32 * 0.078).clamp(24.0, 96.0))
        }
    };
    if let Some(style) = style {
        style.apply_to(&mut theme);
    }
    if let Some(mode) = args.writing_mode {
        theme.writing_mode = mode;
    }
    if let Some(px) = args.font_px {
        theme.resize_text(px.clamp(8.0, 400.0));
    }
    for (value, target) in [
        (&args.sung, &mut theme.sung),
        (&args.unsung, &mut theme.unsung),
        (&args.idle, &mut theme.idle),
    ] {
        if let Some(text) = value {
            *target = parse_hex_color(text)
                .ok_or_else(|| format!("{text:?} is not a 0xRRGGBB or #RRGGBB colour"))?;
        }
    }
    if let Some(feather) = args.feather {
        theme.wipe_feather = feather.clamp(0.0, 4.0);
    }
    if let Some(glow) = args.glow {
        theme.glow = glow.clamp(0.0, 1.0);
    }
    if args.accent {
        theme.sung = renderer.accent().unwrap_or(theme.sung);
    }
    Ok(theme)
}

/// Draw the moment `--at` names and write it to the file `--out` names.
fn write_frame(
    args: &Args,
    lyrics: &Lyrics,
    renderer: &mut Renderer,
    theme: &Theme,
) -> Result<(), String> {
    let metrics = renderer.metrics();
    let scene = Builder::new(lyrics, theme, &metrics, args.width, args.height)
        .with_notice(args.notice.as_deref())
        .build(args.at, &mut lyrics.cursor());
    renderer.render(&scene);
    let rgba = renderer.canvas().to_rgba();
    lyra_render::png::write_file(&args.out, args.width, args.height, &rgba)
        .map_err(|err| format!("cannot write {}: {err}", args.out))?;
    println!(
        "wrote {} ({}x{}, {} glyphs, line {:?})",
        args.out,
        args.width,
        args.height,
        scene.glyph_count(),
        scene.line_index
    );
    Ok(())
}

/// Write the frame again whenever a file of the package changes.
fn watch(args: &Args, path: &str, lyrics: &Lyrics, renderer: &mut Renderer) {
    let deadline = Instant::now() + Duration::from_secs(args.seconds.unwrap_or(600).max(1));
    println!("watching {path}, writing {} on change", args.out);
    let mut redraw = || {
        let package = Package::read(path)?;
        let style = Some(&package.style);
        renderer.set_font(&font_for(args, style)?)?;
        package.show_pictures(renderer);
        let theme = theme_for(args, style, renderer)?;
        write_frame(args, lyrics, renderer, &theme)
    };
    let folder = package_folder(path);
    let mut drawn = stamp(&folder);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        let now = stamp(&folder);
        if now == drawn {
            continue;
        }
        drawn = now;
        // A package in the middle of an edit: the picture stays as it is.
        if let Err(message) = redraw() {
            eprintln!("error: {message}");
        }
    }
}

/// What a frame costs.
fn bench(args: &Args, frames: u32, lyrics: &Lyrics, renderer: &mut Renderer, theme: &Theme) {
    let metrics = renderer.metrics();
    let builder = Builder::new(lyrics, theme, &metrics, args.width, args.height)
        .with_notice(args.notice.as_deref());
    let mut cursor = lyrics.cursor();
    let mut samples = Vec::with_capacity(frames as usize);
    for frame in 0..frames.max(1) {
        let t = args.at + (frame as i64) * 16;
        let start = Instant::now();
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
}

/// `0xRRGGBB` or `#RRGGBB`.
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
            println!(
                "usage: lyra-demo [lyrics-file] [--at MS] [--out PNG] [--width N] [--height N]"
            );
            println!("       [--style PACKAGE [--watch [--seconds N]]] [--font PATH] [--font-family NAME]");
            println!("       [--font-weight bold] [--font-style italic] [--font-size PX]");
            println!(
                "       [--sung RRGGBB] [--unsung RRGGBB] [--idle RRGGBB] [--feather F] [--glow F]"
            );
            println!("       [--art PATH [--accent]] [--notice TEXT] [--no-translations]");
            println!("       [--backdrop light|dark|none] [--shadow none] [--bench N]");
            println!("       [--vertical | --writing-mode horizontal|vertical]");
            println!("       [--window [--follow] [--seconds N] [--monitor N]]");
            println!("       [--cache DIR] [--library DIR] [--frame PNG [--frame-at SECONDS]]");
            println!("       lyra-demo --spectrum PNG [--spectrum-style 0-8]");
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
        writing_mode: None,
        watch: false,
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
            "--vertical" => {
                out.writing_mode = Some(WritingMode::Vertical);
                i += 1;
            }
            "--writing-mode" => {
                out.writing_mode = Some(match value()?.to_ascii_lowercase().as_str() {
                    "horizontal" | "horizontal-tb" => WritingMode::Horizontal,
                    "vertical" | "vertical-rl" => WritingMode::Vertical,
                    other => {
                        return Err(format!(
                            "--writing-mode expects horizontal or vertical, got {other:?}"
                        ))
                    }
                });
                i += 2;
            }
            "--watch" => {
                out.watch = true;
                i += 1;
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
    let follows = out.window && out.follow;
    if out.path.is_none() && !follows && out.spectrum.is_none() {
        return Err("a lyrics file is required unless --window --follow is used".to_string());
    }
    if out.watch && out.style.is_none() {
        return Err("--watch needs --style: there is nothing else to watch".to_string());
    }
    Ok(Some(out))
}

/// What the overlay should say while it has nothing to show.
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq)]
enum Lookup {
    Idle,
    Looking,
    Missing,
    Found,
}

#[cfg(windows)]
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

/// Live overlay: build, rasterise and present a frame roughly 60 times a second.
///
/// Without a lyrics file, the words of the playing track are looked up on a worker
/// thread, so a network round trip never stalls the frame.
#[cfg(windows)]
fn run_window(
    args: &Args,
    style: Option<&Style>,
    mut lyrics: Lyrics,
    mut renderer: Renderer,
    mut theme: Theme,
) -> Result<(), String> {
    use std::sync::mpsc::{self, RecvTimeoutError};

    use lyra_render::window::Overlay;
    use lyra_resolve::{Resolver, TrackKey};
    use lyra_smtc::{age_us_from, filetime_now, Event, Watcher, COVER_WAIT};

    let (width, height, follow) = (args.width, args.height, args.follow);
    let auto = args.path.is_none();
    let overlay = Overlay::on_monitor(width, height, 0.55, args.monitor)?;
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

    // Resolution runs off the render thread. Each result says which track it was
    // for, since the player may have moved on by the time it arrives.
    let (request_tx, request_rx) = mpsc::channel::<TrackKey>();
    let (result_tx, result_rx) = mpsc::channel::<(TrackKey, Option<lyra_resolve::Resolved>)>();
    if auto {
        let mut resolver = Resolver::new().with_network();
        if let Some(dir) = &args.cache {
            resolver = resolver.with_cache_dir(dir);
        }
        if let Some(dir) = &args.library {
            resolver = resolver.with_local_dir(dir);
        }
        match &resolver.cache_dir {
            Some(dir) => println!("lyric cache: {}", dir.display()),
            None => println!("lyric cache: disabled, no writable directory"),
        }
        std::thread::Builder::new()
            .name("lyra-resolve".into())
            .spawn(move || {
                while let Ok(mut key) = request_rx.recv() {
                    // Skipping through a playlist queues a request per song, and
                    // only the last one is still wanted.
                    while let Ok(newer) = request_rx.try_recv() {
                        key = newer;
                    }
                    let found = match resolver.resolve(&key) {
                        Ok(found) => found,
                        Err(err) => {
                            eprintln!("{err}");
                            None
                        }
                    };
                    if result_tx.send((key, found)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }

    let metrics = renderer.metrics();
    let deadline = args
        .seconds
        .map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let started = Instant::now();
    let mut cursor = lyrics.cursor();
    let mut last_key: Option<TrackKey> = None;
    // The picture from `--art` stays, whatever the player shows.
    let own_artwork = renderer.has_artwork();
    // When the cover of the song before goes, should no new one come.
    let mut cover_expires: Option<Instant> = None;

    println!(
        "overlay running{}, press Esc in this console to stop",
        if follow {
            " (following the media session)"
        } else {
            ""
        }
    );
    loop {
        if !overlay.pump() || escape_pressed() {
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
                    let key = TrackKey {
                        title: info.title.clone(),
                        artist: info.artist.clone(),
                        album: info.album.clone(),
                        duration_ms: info.duration_ms,
                    };
                    let known = last_key.as_ref() == Some(&key);
                    let same_song = last_key.map_or(false, |last| last.same_song(&key));
                    last_key = Some(key.clone());
                    if !same_song {
                        cover_expires = Some(Instant::now() + COVER_WAIT);
                    }
                    if auto && !known {
                        // The previous song's words must not stay on screen while
                        // the new track is looked up. Those of a song whose length
                        // only came late do.
                        if !same_song {
                            lyrics = Lyrics::new();
                            cursor = lyrics.cursor();
                        }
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
                    last_key = None;
                    cover_expires = Some(Instant::now() + COVER_WAIT);
                    if auto {
                        lyrics = Lyrics::new();
                        cursor = lyrics.cursor();
                        lookup = Lookup::Idle;
                    }
                }
                Ok(Event::Artwork { .. }) if own_artwork => {}
                Ok(Event::Artwork { id, bytes }) => {
                    if !renderer.set_artwork(Some(&bytes)) {
                        eprintln!("artwork for {id} did not decode ({} bytes)", bytes.len());
                    }
                    cover_expires = None;
                    theme = theme_for(args, style, &renderer)?;
                }
                Ok(Event::Error(message)) => eprintln!("watcher: {message}"),
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {}
            }
        }
        if !own_artwork && cover_expires.map_or(false, |at| Instant::now() >= at) {
            cover_expires = None;
            renderer.set_artwork(None);
            theme = theme_for(args, style, &renderer)?;
        }

        while let Ok((key, found)) = result_rx.try_recv() {
            if !key.still_answers(last_key.as_ref(), found.is_some()) {
                continue;
            }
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
                    // Words from a lookup made before the length was known were
                    // for another recording.
                    lyrics = Lyrics::new();
                    cursor = lyrics.cursor();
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
        if let Some(path) = &args.frame {
            let late = started.elapsed() >= Duration::from_secs(args.frame_at);
            if late && lookup == Lookup::Found {
                let rgba = renderer.canvas().to_rgba();
                lyra_render::png::write_file(path, width, height, &rgba)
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
    _args: &Args,
    _style: Option<&Style>,
    _lyrics: Lyrics,
    _renderer: Renderer,
    _theme: Theme,
) -> Result<(), String> {
    Err("window mode needs Windows".to_string())
}

/// Whether Esc was pressed in the console this program runs in.
///
/// The overlay never has the focus. Asking for the key whatever window has it would
/// take an Esc that is meant for a game or a browser.
#[cfg(windows)]
fn escape_pressed() -> bool {
    extern "C" {
        fn _kbhit() -> i32;
        fn _getch() -> i32;
    }
    const ESC: i32 = 0x1B;

    while unsafe { _kbhit() } != 0 {
        match unsafe { _getch() } {
            ESC => return true,
            // The first of the two codes of an arrow or function key.
            0x00 | 0xE0 => {
                unsafe { _getch() };
            }
            _ => {}
        }
    }
    false
}

/// Render the spectrum bars from a synthetic chord, so the drawing can be
/// inspected without OBS. The analyser is the same one the plugin runs.
fn write_spectrum(path: &str, width: u32, height: u32, style: i64) -> Result<(), String> {
    let mut analyzer = lyra_spectrum::Analyzer::new(48_000.0, 2048, 64);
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
    let mut canvas = lyra_render::Canvas::new(width, height);
    let options = lyra_render::spectrum::Bars {
        style: lyra_render::spectrum::Style::from_index(style),
        ..lyra_render::spectrum::Bars::default()
    };
    // The history styles need a trail, so feed the analyser a few frames first;
    // a still frame of a waterfall would otherwise show a single row.
    let mut history = lyra_render::spectrum::History::new();
    for step in 0..options.history {
        let mut shifted = samples.clone();
        let shift = step * 97;
        let length = shifted.len();
        shifted.rotate_left(shift % length);
        analyzer.push(&shifted, 1);
        analyzer.tick(std::time::Duration::from_micros(16_667));
        canvas.clear();
        lyra_render::spectrum::draw(&mut canvas, analyzer.bands(), &options, &mut history);
    }
    let rgba = canvas.to_rgba();
    lyra_render::png::write_file(path, width, height, &rgba).map_err(|e| e.to_string())?;
    println!(
        "wrote {path} ({width}x{height}, {} bands)",
        analyzer.bands().len()
    );
    Ok(())
}
