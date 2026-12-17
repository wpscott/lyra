//! The OBS source: lifecycle callbacks, SMTC session, and the `gs_*` upload.
//!
//! Rendering is deliberately dumb. The scene is rasterised into a BGRA canvas by
//! `lyra-render`, un-premultiplied and pushed into one `GS_DYNAMIC` texture, then
//! drawn with `obs_source_draw`. No effects, no shaders, no render targets: the
//! same pixels the standalone overlay shows.

#![allow(unsafe_code)]

use std::ffi::{c_char, c_void, CString};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use lyra_clock::MediaClock;
use lyra_model::Cursor;
use lyra_parse::Lyrics;
use lyra_render::{FontSource, Renderer};
use lyra_scene::{Builder, Color, Outline, Theme, WritingMode};
use lyra_smtc::COVER_WAIT;
use lyra_style::Style;

use crate::log::{self, guarded};
use crate::obs::*;
use crate::spectrum::Meter;
use crate::{locale, style::Package};

mod appearance;

const ID: &[u8] = b"lyra_overlay_source\0";
const NAME: &[u8] = b"Lyra Overlay\0";
const KEY_WIDTH: &[u8] = b"width\0";
const KEY_HEIGHT: &[u8] = b"height\0";
const DESC_WIDTH: &[u8] = b"Width\0";
const DESC_HEIGHT: &[u8] = b"Height\0";
/// The size of a new source, in pixels.
const DEFAULT_WIDTH: i64 = 600;
const DEFAULT_HEIGHT: i64 = 300;
const AUTHOR: &[u8] = b"lyra\0";
const DESCRIPTION: &[u8] = b"Renders synced lyrics for the system media session\0";
const EMPTY: &[u8] = b"\0";
const KEY_OFFSET: &[u8] = b"offset\0";
const KEY_FONT_SPEC: &[u8] = b"lyric_font\0";
const DESC_FONT_SPEC: &[u8] = b"Font\0";
const FONT_FACE: &[u8] = b"face\0";
const FONT_SIZE: &[u8] = b"size\0";
const FONT_STYLE: &[u8] = b"style\0";
const FONT_FLAGS: &[u8] = b"flags\0";
const KEY_SUNG: &[u8] = b"sung\0";
const KEY_UNSUNG: &[u8] = b"unsung\0";
const DESC_OFFSET: &[u8] = b"Lyric offset in milliseconds\0";
const DESC_SUNG: &[u8] = b"Sung colour\0";
const DESC_UNSUNG: &[u8] = b"Unsung colour\0";

/// OBS stores colours as 0xBBGGRR.
const DEFAULT_SUNG: i64 = 0x3D_D6_FF;
const DEFAULT_UNSUNG: i64 = 0xF5_ED_EB;
const KEY_IDLE: &[u8] = b"idle\0";
const DESC_IDLE: &[u8] = b"Colour of the lines that are not active\0";
const DEFAULT_BACKGROUND: i64 = 0x0000_0000;

/// Idle text is drawn at 55% alpha, so the property carries the hue only.
const DEFAULT_IDLE: i64 = 0xD1_BF_B8;
const KEY_OUTLINE: &[u8] = b"outline\0";
const KEY_OUTLINE_PX: &[u8] = b"outline_px\0";
const KEY_OUTLINE_COLOUR: &[u8] = b"outline_colour\0";
const DESC_OUTLINE: &[u8] = b"Outline the text\0";
const DESC_OUTLINE_PX: &[u8] = b"Outline width (pixels)\0";
const DESC_OUTLINE_COLOUR: &[u8] = b"Outline colour\0";
/// The stroke `pink-outline` draws: two pixels of white.
const DEFAULT_OUTLINE_PX: i64 = 2;
const DEFAULT_OUTLINE_COLOUR: i64 = 0xFF_FF_FF;
/// A wider stroke closes the counters of the letters.
const MAX_OUTLINE_PX: i64 = 20;
const KEY_FORGET: &[u8] = b"forget_current\0";
const DESC_FORGET: &[u8] = b"Forget the current lyric (it was the wrong song)\0";
const KEY_ALLOW: &[u8] = b"allow_current\0";
const DESC_ALLOW: &[u8] = b"Trust this track again (clear its refusals)\0";
const KEY_ACCENT: &[u8] = b"accent\0";
const KEY_TRANSPARENT: &[u8] = b"transparent\0";
const KEY_ART_BACKDROP: &[u8] = b"art_backdrop\0";
const DESC_ART_BACKDROP: &[u8] = b"Show the artwork as background\0";
const DESC_TRANSPARENT: &[u8] = b"Transparent background (keep decorations and animations)\0";
const KEY_BACKGROUND: &[u8] = b"background\0";
/// The folder name of the package. A place in the list would mean another package
/// as soon as one is added or removed.
const KEY_STYLE: &[u8] = b"style_package\0";
const DESC_BACKGROUND: &[u8] = b"Background colour (fallback when artwork is unavailable)\0";
const DESC_ACCENT: &[u8] = b"Take the sung colour from the artwork\0";
const DESC_STYLE: &[u8] = b"Style package\0";
const KEY_RESTORE: &[u8] = b"restore_appearance\0";
const DESC_RESTORE: &[u8] = b"Reset font, colours, outline and background\0";
const KEY_VERTICAL: &[u8] = b"vertical\0";
const DESC_VERTICAL: &[u8] = b"Vertical CJK text (Chinese and Japanese)\0";

/// A static holding raw pointers needs an explicit `Sync` promise.
struct SyncInfo(ObsSourceInfo);
unsafe impl Sync for SyncInfo {}

static INFO: SyncInfo = SyncInfo(ObsSourceInfo {
    id: ID.as_ptr() as *const c_char,
    type_: OBS_SOURCE_TYPE_INPUT,
    output_flags: OUTPUT_FLAGS,
    get_name: Some(source_name),
    create: Some(source_create),
    destroy: Some(source_destroy),
    get_width: Some(source_width),
    get_height: Some(source_height),
    get_defaults: Some(source_defaults),
    get_properties: Some(source_properties),
    update: Some(source_update),
    activate: None,
    deactivate: None,
    show: None,
    hide: None,
    video_tick: Some(source_tick),
    video_render: Some(source_render),
});

/// One source instance. libobs hands the same pointer to every callback, so
/// the state lives behind a mutex: `update` arrives on the UI thread while
/// `video_tick` and `video_render` arrive on the graphics thread.
struct Source {
    /// The OBS source that owns this data. The reset button reads its live settings.
    owner: *mut c_void,
    inner: std::sync::Mutex<Inner>,
}

/// Everything a source owns.
struct Inner {
    width: u32,
    height: u32,
    theme: Theme,
    meters: Vec<Meter>,
    audio: lyra_scene::AudioLevels,
    renderer: Option<Renderer>,
    bgra: Vec<u8>,
    texture: *mut c_void,
    texture_size: (u32, u32),
    /// The cover the player published.
    cover: Option<Vec<u8>>,
    /// When the previous track's cover is dropped, unless a new one came first.
    cover_expires: Option<Instant>,
    /// The font the renderer draws with.
    font: Option<FontSource>,
    /// Whether the artwork decides the sung colour.
    accent: bool,
    /// The sung colour and gradient for when the artwork does not decide.
    sung: (Color, Option<(Color, Color)>),
    /// A plain colour behind the words, hidden while the artwork is shown.
    background: Option<Color>,
    session: Session,
}

// The graphics thread touches the texture handle only under the lock.
unsafe impl Send for Inner {}

/// What the resolver worker is asked to do.
#[derive(Debug)]
enum Request {
    Resolve(lyra_resolve::TrackKey),
    /// Forget this track and refuse the document that was served.
    Forget(lyra_resolve::TrackKey),
    /// Clear every refusal recorded for this track.
    Allow(lyra_resolve::TrackKey),
}

/// A finished lookup, and the track it was for.
type Answer = (lyra_resolve::TrackKey, Option<lyra_resolve::Resolved>);

/// Look up whatever is wanted now, until the source goes away.
///
/// Skipping through a playlist queues one request per song and each lookup takes
/// seconds, so only the last one is looked up. Repairs are always carried out:
/// they change the cache whether or not their answer is still wanted.
fn serve(
    resolver: &lyra_resolve::Resolver,
    requests: &Receiver<Request>,
    answers: &Sender<Answer>,
) {
    while let Ok(request) = requests.recv() {
        let mut key = prepare(resolver, request);
        while let Ok(newer) = requests.try_recv() {
            key = prepare(resolver, newer);
        }
        // A document that breaks the lookup must not be the end of all others.
        let found = guarded("looking up lyrics", None, || {
            resolver.resolve(&key).ok().flatten()
        });
        if answers.send((key, found)).is_err() {
            break;
        }
    }
}

/// Carry out the repair a request asks for, and say which track to look up.
fn prepare(resolver: &lyra_resolve::Resolver, request: Request) -> lyra_resolve::TrackKey {
    match request {
        Request::Resolve(key) => key,
        Request::Forget(key) => {
            // Drop the wrong lyric and refuse it, then look again so the next
            // best source can answer immediately.
            let refused = resolver.forget(&key);
            log::info(&format!("forgot the lyric, {} refused", refused.len()));
            log::debug(&format!(
                "forgot {} - {}: {refused:?}",
                key.artist, key.title
            ));
            key
        }
        Request::Allow(key) => {
            let needle = format!("{} - {}", key.title, key.artist);
            let allowed = resolver.allow(&needle);
            log::info(&format!("cleared {} refusal(s)", allowed.len()));
            log::debug(&format!("allowed {needle} again: {allowed:?}"));
            key
        }
    }
}

/// What the source should say while it has nothing to show.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Lookup {
    Idle,
    Looking,
    Missing,
    Found,
}

impl Lookup {
    fn notice(self) -> Option<String> {
        match self {
            Lookup::Idle => Some(locale::string(
                "NoticeWaiting",
                "waiting for a media session",
            )),
            Lookup::Looking => Some(locale::string("NoticeLooking", "looking up lyrics")),
            Lookup::Missing => Some(locale::string("NoticeMissing", "no synced lyrics found")),
            Lookup::Found => None,
        }
    }
}

/// What a tick produced for the renderer.
#[derive(Default)]
struct TickOutput {
    /// Fresh artwork bytes from the media session.
    artwork: Option<Vec<u8>>,
    /// The track changed or ended, so the art on screen belongs to another song.
    new_track: bool,
}

struct Session {
    watcher: Option<lyra_smtc::Watcher>,
    /// What the watcher sees.
    events: Option<Receiver<lyra_smtc::Event>>,
    request_tx: Option<Sender<Request>>,
    result_rx: Option<Receiver<Answer>>,
    clock: MediaClock,
    lyrics: Option<Arc<Lyrics>>,
    cursor: Cursor,
    last_key: Option<lyra_resolve::TrackKey>,
    lookup: Lookup,
    started: bool,
}

impl Session {
    fn new() -> Self {
        Self {
            watcher: None,
            events: None,
            request_tx: None,
            result_rx: None,
            clock: MediaClock::new(),
            lyrics: None,
            cursor: Cursor::new(),
            last_key: None,
            lookup: Lookup::Idle,
            started: false,
        }
    }

    /// A new track clears what is on screen.
    ///
    /// Players republish their metadata while the same song plays, so only a
    /// different identity acts: otherwise the words would blink away mid-line. An
    /// album or a length that comes late starts another lookup, which knows more,
    /// and the words stay until it has ended.
    fn on_session(&mut self, info: &lyra_smtc::MediaInfo, out: &mut TickOutput) {
        let key = lyra_resolve::TrackKey {
            title: info.title.clone(),
            artist: info.artist.clone(),
            album: info.album.clone(),
            duration_ms: info.duration_ms,
        };
        if self.last_key.as_ref() == Some(&key) {
            return;
        }

        let playing = self.last_key.as_ref();
        if !playing.map_or(false, |playing| playing.same_song(&key)) {
            self.lyrics = None;
            // A picture that came earlier belongs to the track before.
            out.artwork = None;
            out.new_track = true;
        }
        self.last_key = Some(key.clone());
        self.lookup = if key.is_usable() {
            Lookup::Looking
        } else {
            Lookup::Idle
        };
        log::debug(&format!("session {:?} - {:?}", key.title, key.artist));
        if key.is_usable() {
            if let Some(request_tx) = &self.request_tx {
                let _ = request_tx.send(Request::Resolve(key));
            }
        }
    }

    fn spawn_resolver(&mut self) {
        let (request_tx, request_rx) = mpsc::channel::<Request>();
        let (result_tx, result_rx) = mpsc::channel::<Answer>();
        let spawned = std::thread::Builder::new()
            .name("lyra-obs-resolve".into())
            .spawn(move || {
                let mut resolver = lyra_resolve::Resolver::new().with_network();
                // The plugin keeps its own cache, so repairing a lyric in OBS leaves
                // the desktop overlay alone and vice versa. The path needs no
                // configuration: it sits beside the standalone cache. The module
                // writes it to the log when it loads.
                if let Some(dir) = lyra_resolve::cache::obs_dir() {
                    resolver = resolver.with_cache_dir(dir);
                }
                serve(&resolver, &request_rx, &result_tx);
            });
        if spawned.is_ok() {
            self.request_tx = Some(request_tx);
            self.result_rx = Some(result_rx);
        }
    }

    /// Start the watcher and the resolver worker with the first tick, so `create`
    /// stays cheap.
    fn start(&mut self) {
        self.started = true;
        match lyra_smtc::Watcher::start() {
            Ok((watcher, events)) => {
                self.watcher = Some(watcher);
                self.events = Some(events);
            }
            Err(err) => log::warning(&format!("cannot follow the media player: {err}")),
        }

        self.spawn_resolver();
    }

    fn tick(&mut self) -> TickOutput {
        if !self.started {
            self.start();
        }

        let mut out = TickOutput::default();
        while let Some(Ok(event)) = self.events.as_ref().map(Receiver::try_recv) {
            match event {
                lyra_smtc::Event::Session(info) => self.on_session(&info, &mut out),
                lyra_smtc::Event::Position {
                    position_ms,
                    updated_filetime,
                    playing,
                    rate,
                } => {
                    let age_us =
                        lyra_smtc::age_us_from(updated_filetime, lyra_smtc::filetime_now());
                    self.clock.observe_age(position_ms, age_us, playing, rate);
                }
                lyra_smtc::Event::Artwork { bytes, .. } => out.artwork = Some(bytes),
                lyra_smtc::Event::Closed => {
                    self.lookup = Lookup::Idle;
                    self.lyrics = None;
                    self.last_key = None;
                    out.artwork = None;
                    out.new_track = true;
                }
                lyra_smtc::Event::Error(message) => {
                    log::warning(&format!("cannot follow the media player: {message}"));
                }
            }
        }

        if let Some(results) = &self.result_rx {
            while let Ok((key, found)) = results.try_recv() {
                if !key.still_answers(self.last_key.as_ref(), found.is_some()) {
                    continue;
                }
                match found {
                    Some(found) => {
                        log::info(&format!(
                            "{} lines of lyrics from {}",
                            found.lyrics.len(),
                            found.source.as_str()
                        ));
                        self.lookup = Lookup::Found;
                        self.lyrics = Some(Arc::new(found.lyrics));
                        self.cursor = Cursor::new();
                    }
                    None => {
                        log::info("no lyrics found");
                        self.lookup = Lookup::Missing;
                        self.lyrics = None;
                    }
                }
            }
        }

        out
    }

    /// Shift the lyric timeline without touching the player.
    fn set_offset(&mut self, offset_ms: i64) {
        self.clock.set_user_offset_ms(offset_ms);
    }

    /// What to draw when there is no line to show.
    fn notice(&self) -> Option<String> {
        if self.lyrics.is_some() {
            None
        } else {
            self.lookup.notice()
        }
    }

    fn position_ms(&self) -> i64 {
        if self.clock.is_ready() {
            self.clock.position_ms()
        } else {
            0
        }
    }
}

/// What a source looks like before a package or a property touches it.
fn base_theme(height: u32) -> Theme {
    Theme {
        backdrop: None,
        artwork: false,
        // The source is its own rectangle, so the text block is centred in it.
        center_vertically: true,
        ..Theme::sized((height as f32 * 0.11).clamp(16.0, 160.0))
    }
}

/// The style package the settings select, and the folder its images are in.
unsafe fn selected_package(settings: *mut c_void) -> Option<(Style, PathBuf)> {
    let selected = read_string(settings, KEY_STYLE);
    if selected.is_empty() {
        return None;
    }
    load_package(&selected, &crate::style::packages())
}

/// The package in the folder `selected`. Why there is none is in the log.
fn load_package(selected: &str, packages: &[Package]) -> Option<(Style, PathBuf)> {
    let Some(package) = packages.iter().find(|package| package.name == selected) else {
        log::warning(&format!("style {selected} is not installed"));
        return None;
    };
    match Style::from_path(&package.manifest) {
        Ok(style) => {
            for warning in &style.warnings {
                log::warning(&format!("style {}: {warning}", package.name));
            }
            let directory = package.manifest.parent().map(PathBuf::from);
            Some((style, directory.unwrap_or_default()))
        }
        Err(err) => {
            log::warning(&format!("style {} failed: {err}", package.name));
            None
        }
    }
}

impl Inner {
    fn new(width: u32, height: u32) -> Self {
        let font = FontSource::system();
        let renderer = font
            .as_ref()
            .and_then(|source| Renderer::new(width, height, source).ok());
        let theme = base_theme(height);
        Self {
            width,
            height,
            sung: (theme.sung, theme.gradient),
            theme,
            meters: Vec::new(),
            audio: lyra_scene::AudioLevels::default(),
            renderer,
            bgra: Vec::new(),
            texture: std::ptr::null_mut(),
            texture_size: (0, 0),
            cover: None,
            cover_expires: None,
            font,
            accent: false,
            background: None,
            session: Session::new(),
        }
    }

    /// Read the settings into the theme and the clock.
    unsafe fn apply_settings(&mut self, settings: *mut c_void) {
        if settings.is_null() {
            return;
        }
        self.session
            .set_offset(read_int_raw(settings, KEY_OFFSET, 0));
        let package = selected_package(settings);
        self.apply_look(settings, package.as_ref());
    }

    /// Build the theme from the package and the properties.
    ///
    /// A property has a value even when nobody touched it, and those defaults are
    /// the look of a source without a package. Over a package only the properties
    /// the user changed count; the defaults would paint over all of it.
    unsafe fn apply_look(&mut self, settings: *mut c_void, package: Option<&(Style, PathBuf)>) {
        let style = package.map(|(style, _)| style);
        let counts = |key: &[u8]| obs_data_has_user_value(settings, key.as_ptr().cast());
        let colour = |key: &[u8], fallback: i64| {
            crate::color::from_bgr(read_int_raw(settings, key, fallback))
        };

        let mut theme = appearance::theme(self.height, style);
        let transparent = appearance::apply_transparency(settings, style, &mut theme);
        if counts(KEY_VERTICAL) {
            theme.writing_mode = if read_bool(settings, KEY_VERTICAL) {
                WritingMode::Vertical
            } else {
                WritingMode::Horizontal
            };
        }

        let font = if counts(KEY_FONT_SPEC) {
            read_font(settings, KEY_FONT_SPEC)
        } else {
            FontSpec::default()
        };
        if font.size > 0.0 {
            theme.resize_text(font.size);
        }
        if counts(KEY_SUNG) {
            theme.sung = colour(KEY_SUNG, DEFAULT_SUNG);
            // A gradient is drawn instead of the sung colour.
            theme.gradient = None;
        }
        if counts(KEY_UNSUNG) {
            theme.unsung = colour(KEY_UNSUNG, DEFAULT_UNSUNG);
        }
        if counts(KEY_IDLE) {
            theme.idle = colour(KEY_IDLE, DEFAULT_IDLE).with_alpha(theme.idle.a);
        }

        // The outline is a switch, a width and a colour. A package keeps its own
        // stroke until the switch is worked, and takes the width or the colour that
        // was changed; switched on, a package without a stroke gets the dialog's.
        if counts(KEY_OUTLINE) {
            let visible = |outline: &Outline| outline.px > 0.0 && outline.color.a > 0.0;
            let own = theme.outline.filter(visible);
            theme.outline = read_bool(settings, KEY_OUTLINE).then(|| {
                own.unwrap_or(Outline {
                    px: DEFAULT_OUTLINE_PX as f32,
                    color: crate::color::from_bgr(DEFAULT_OUTLINE_COLOUR),
                })
            });
        }
        if let Some(outline) = theme.outline.as_mut() {
            if counts(KEY_OUTLINE_PX) {
                let px = read_int_raw(settings, KEY_OUTLINE_PX, DEFAULT_OUTLINE_PX);
                outline.px = px.clamp(1, MAX_OUTLINE_PX) as f32;
            }
            if counts(KEY_OUTLINE_COLOUR) {
                outline.color = colour(KEY_OUTLINE_COLOUR, DEFAULT_OUTLINE_COLOUR);
            }
        }

        // Decorations, particles and meters have their own layers. Changing
        // the background must never drop or renumber a sprite.
        let panel = appearance::panel(&theme);
        theme.artwork = !transparent
            && if counts(KEY_ART_BACKDROP) {
                read_bool(settings, KEY_ART_BACKDROP)
            } else {
                panel.is_none()
            };
        self.background = None;
        if transparent {
            theme.backdrop = None;
            if let Some(style) = style {
                for (sprite, decoration) in theme.decorations.iter_mut().zip(&style.decorations) {
                    if let Some(size) = decoration.transparent_size_px {
                        sprite.size_px = size;
                    }
                }
            }
        } else {
            self.background = Some(if counts(KEY_BACKGROUND) {
                colour(KEY_BACKGROUND, DEFAULT_BACKGROUND)
            } else {
                panel.unwrap_or_else(|| crate::color::from_bgr(DEFAULT_BACKGROUND))
            });
        }

        self.accent = read_bool(settings, KEY_ACCENT);
        self.sung = (theme.sung, theme.gradient);
        self.theme = theme;

        log::info(&format!(
            "font: face={:?} size={} bold={} italic={}",
            font.face, font.size, font.bold, font.italic
        ));
        let source = match style {
            // The font dialog always names a face, so none was picked here.
            Some(style) if font.face.is_empty() => {
                let text = &style.text;
                let family = text.family.as_deref();
                family
                    .and_then(|family| FontSource::styled(family, text.bold, text.italic))
                    .or_else(|| FontSource::system_styled(text.bold, text.italic))
            }
            _ if font.face.is_empty() => FontSource::system_styled(font.bold, font.italic),
            _ => FontSource::styled(&font.face, font.bold, font.italic),
        };
        match source {
            Some(source) => {
                let fallback = style.and_then(|style| style.text.fallback_family.as_deref());
                self.apply_font(source.with_fallback(fallback));
            }
            None => log::warning(&format!("no font family {:?}", font.face)),
        }
        self.load_sprites(package);
        self.follow_artwork();
    }

    /// Load the package's images, which live beside its manifest. A missing one
    /// is a log line, not a failed update.
    unsafe fn load_sprites(&mut self, package: Option<&(Style, PathBuf)>) {
        self.meters.clear();
        self.audio = lyra_scene::AudioLevels::default();
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        renderer.clear_sprites();
        let Some((style, directory)) = package else {
            return;
        };
        self.meters = Meter::from_style(style);
        for (index, image) in style.image_files().iter().enumerate() {
            let file = directory.join(image);
            match std::fs::read(&file) {
                Ok(bytes) => {
                    if !renderer.set_sprite(index, &bytes) {
                        log::warning(&format!("sprite {} did not decode", file.display()));
                    }
                }
                Err(err) => log::warning(&format!("cannot read {}: {err}", file.display())),
            }
        }
    }

    /// Hand the renderer another font, or build the first one that works.
    fn apply_font(&mut self, source: FontSource) {
        if self.renderer.is_some() && self.font.as_ref() == Some(&source) {
            return;
        }
        log::debug(&format!("font file {}", source.path));
        let loaded = match &mut self.renderer {
            Some(renderer) => renderer.set_font(&source),
            None => Renderer::new(self.width, self.height, &source)
                .map(|renderer| self.renderer = Some(renderer)),
        };
        if let Err(err) = loaded {
            log::warning(&err.to_string());
            return;
        }
        self.font = Some(source);
        // A renderer that was just built knows nothing about the artwork yet.
        if !self.renderer.as_ref().map_or(false, Renderer::has_artwork) {
            self.show_artwork();
        }
    }

    /// Take what a tick found: a new cover, or a track that outlived the old one.
    fn take_cover(&mut self, out: TickOutput, now: Instant) {
        if out.new_track {
            self.cover_expires = Some(now + COVER_WAIT);
        }
        let expired = self.cover_expires.map_or(false, |at| now >= at);
        if out.artwork.is_some() || expired {
            self.cover = out.artwork;
            self.cover_expires = None;
            self.show_artwork();
        }
    }

    /// Show the player's cover. Without one, or with one that does not decode,
    /// there is no artwork.
    fn show_artwork(&mut self) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let cover = self.cover.as_deref();
        if !renderer.set_artwork(cover) {
            if let Some(bytes) = cover {
                let size = bytes.len();
                log::warning(&format!("the cover did not decode ({size} bytes)"));
            }
        }
        self.follow_artwork();
    }

    /// Adjust the parts of the theme that depend on the artwork: it hides a plain
    /// background colour, and it may have a colour for the sung text.
    fn follow_artwork(&mut self) {
        let renderer = self.renderer.as_ref();
        if let Some(colour) = self.background {
            let hidden = self.theme.artwork && renderer.map_or(false, Renderer::has_artwork);
            self.theme.backdrop = if hidden { None } else { Some(colour) };
        }
        let accent = renderer
            .filter(|_| self.accent)
            .and_then(Renderer::accent)
            .map(|accent| (accent, None));
        (self.theme.sung, self.theme.gradient) = accent.unwrap_or(self.sung);
    }

    /// Rasterise and upload. Called inside the graphics context.
    unsafe fn draw(&mut self, effect: *mut c_void) {
        let now = self.session.position_ms();
        let Some(renderer) = &mut self.renderer else {
            return;
        };

        let notice = self.session.notice();
        let mut scene = {
            let empty = Lyrics::new();
            let document = self.session.lyrics.as_deref().unwrap_or(&empty);
            let metrics = renderer.metrics();
            let builder = Builder::new(document, &self.theme, &metrics, self.width, self.height)
                .with_audio(self.audio)
                .with_notice(notice.as_deref());
            builder.build(now, &mut self.session.cursor)
        };
        for meter in &self.meters {
            meter.draw(&mut scene);
        }
        renderer.render(&scene);

        let canvas = renderer.canvas();
        let (width, height) = (canvas.width, canvas.height);
        if width == 0 || height == 0 {
            return;
        }

        canvas.write_straight_bgra(&mut self.bgra);
        if self.texture.is_null() || self.texture_size != (width, height) {
            if !self.texture.is_null() {
                gs_texture_destroy(self.texture);
            }
            self.texture =
                gs_texture_create(width, height, GS_BGRA, 1, std::ptr::null(), GS_DYNAMIC);
            self.texture_size = (width, height);
        }
        if self.texture.is_null() {
            return;
        }

        gs_texture_set_image(self.texture, self.bgra.as_ptr(), width * 4, false);

        // `obs_source_draw` binds the default effect, its technique and the
        // vertex shader; calling `gs_draw_sprite` directly leaves no shader and
        // libobs logs "No vertex shader specified" every frame.
        let _ = effect;
        obs_source_draw(self.texture, 0, 0, width, height, false);
    }
}

// ---------------------------------------------------------------------------
// libobs callbacks
// ---------------------------------------------------------------------------

/// Lock the source state.
///
/// libobs calls `update` from the UI thread and `video_tick`/`video_render` from
/// the graphics thread, so every callback goes through this lock.
unsafe fn lock_source(data: *mut c_void) -> Option<std::sync::MutexGuard<'static, Inner>> {
    if data.is_null() {
        return None;
    }
    let source = &*(data as *const Source);
    Some(
        source
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    )
}

unsafe extern "C" fn source_name(_type_data: *mut c_void) -> *const c_char {
    locale::label("OverlayName", NAME)
}

unsafe extern "C" fn source_create(settings: *mut c_void, source: *mut c_void) -> *mut c_void {
    guarded("creating the overlay", std::ptr::null_mut(), || {
        let width = read_int(settings, KEY_WIDTH, DEFAULT_WIDTH) as u32;
        let height = read_int(settings, KEY_HEIGHT, DEFAULT_HEIGHT) as u32;
        let mut inner = Inner::new(width.clamp(64, 7680), height.clamp(64, 4320));
        inner.apply_settings(settings);
        Box::into_raw(Box::new(Source {
            owner: source,
            inner: std::sync::Mutex::new(inner),
        })) as *mut c_void
    })
}

unsafe extern "C" fn source_destroy(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    guarded("removing the overlay", (), || {
        let source = Box::from_raw(data as *mut Source);
        let mut inner = source
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(watcher) = &mut inner.session.watcher {
            watcher.stop();
        }
        if !inner.texture.is_null() {
            obs_enter_graphics();
            gs_texture_destroy(inner.texture);
            obs_leave_graphics();
        }
    });
}

unsafe extern "C" fn source_width(data: *mut c_void) -> u32 {
    guarded("measuring the overlay", 0, || {
        lock_source(data).map_or(0, |inner| inner.width)
    })
}

unsafe extern "C" fn source_height(data: *mut c_void) -> u32 {
    guarded("measuring the overlay", 0, || {
        lock_source(data).map_or(0, |inner| inner.height)
    })
}

unsafe extern "C" fn source_defaults(settings: *mut c_void) {
    guarded("setting the defaults", (), || set_defaults(settings));
}

unsafe fn set_defaults(settings: *mut c_void) {
    obs_data_set_default_int(settings, KEY_WIDTH.as_ptr() as *const c_char, DEFAULT_WIDTH);
    obs_data_set_default_int(
        settings,
        KEY_HEIGHT.as_ptr() as *const c_char,
        DEFAULT_HEIGHT,
    );
    obs_data_set_default_int(settings, KEY_OFFSET.as_ptr() as *const c_char, 0);
    obs_data_set_default_string(
        settings,
        KEY_STYLE.as_ptr() as *const c_char,
        EMPTY.as_ptr() as *const c_char,
    );
    appearance::defaults(settings, None);
}

unsafe extern "C" fn source_properties(data: *mut c_void) -> *mut c_void {
    guarded("building the dialog", std::ptr::null_mut(), || {
        properties(data)
    })
}

unsafe fn properties(data: *mut c_void) -> *mut c_void {
    let props = obs_properties_create();
    let _ = obs_properties_add_int(
        props,
        KEY_WIDTH.as_ptr() as *const c_char,
        locale::label("Width", DESC_WIDTH),
        320,
        3840,
        1,
    );
    let _ = obs_properties_add_int(
        props,
        KEY_HEIGHT.as_ptr() as *const c_char,
        locale::label("Height", DESC_HEIGHT),
        80,
        1080,
        1,
    );
    let _ = obs_properties_add_int(
        props,
        KEY_OFFSET.as_ptr() as *const c_char,
        locale::label("Offset", DESC_OFFSET),
        -5000,
        5000,
        10,
    );
    // Style packages found under the plugin's data directory.
    let style = obs_properties_add_list(
        props,
        KEY_STYLE.as_ptr() as *const c_char,
        locale::label("Style", DESC_STYLE),
        OBS_COMBO_TYPE_LIST,
        OBS_COMBO_FORMAT_STRING,
    );
    offer_packages(style, &crate::style::packages());
    obs_property_set_modified_callback(style, appearance::style_changed);
    let _ = obs_properties_add_bool(
        props,
        KEY_VERTICAL.as_ptr() as *const c_char,
        locale::label("VerticalText", DESC_VERTICAL),
    );

    // OBS supplies its own font dialog, so face, size, weight and slant all
    // come from one control the user already knows.
    let _ = obs_properties_add_font(
        props,
        KEY_FONT_SPEC.as_ptr() as *const c_char,
        locale::label("Font", DESC_FONT_SPEC),
    );
    let _ = obs_properties_add_color(
        props,
        KEY_SUNG.as_ptr() as *const c_char,
        locale::label("SungColour", DESC_SUNG),
    );
    // The cover's colour takes the place of the one above, which stays for a
    // track without a cover.
    let _ = obs_properties_add_bool(
        props,
        KEY_ACCENT.as_ptr() as *const c_char,
        locale::label("AccentColour", DESC_ACCENT),
    );
    let _ = obs_properties_add_color(
        props,
        KEY_UNSUNG.as_ptr() as *const c_char,
        locale::label("UnsungColour", DESC_UNSUNG),
    );
    let _ = obs_properties_add_color(
        props,
        KEY_IDLE.as_ptr() as *const c_char,
        locale::label("IdleColour", DESC_IDLE),
    );
    // A stroke around the letters, set the way OBS's own text source sets one.
    let outline = obs_properties_add_bool(
        props,
        KEY_OUTLINE.as_ptr() as *const c_char,
        locale::label("Outline", DESC_OUTLINE),
    );
    obs_property_set_modified_callback(outline, appearance::toggle);
    let _ = obs_properties_add_int(
        props,
        KEY_OUTLINE_PX.as_ptr() as *const c_char,
        locale::label("OutlineWidth", DESC_OUTLINE_PX),
        1,
        MAX_OUTLINE_PX as i32,
        1,
    );
    let _ = obs_properties_add_color(
        props,
        KEY_OUTLINE_COLOUR.as_ptr() as *const c_char,
        locale::label("OutlineColour", DESC_OUTLINE_COLOUR),
    );
    let transparent = obs_properties_add_bool(
        props,
        KEY_TRANSPARENT.as_ptr() as *const c_char,
        locale::label("TransparentBackground", DESC_TRANSPARENT),
    );
    obs_property_set_modified_callback(transparent, appearance::style_changed);
    let _ = obs_properties_add_bool(
        props,
        KEY_ART_BACKDROP.as_ptr() as *const c_char,
        locale::label("ArtworkBackdrop", DESC_ART_BACKDROP),
    );
    let _ = obs_properties_add_color(
        props,
        KEY_BACKGROUND.as_ptr() as *const c_char,
        locale::label("BackgroundColour", DESC_BACKGROUND),
    );
    let _ = obs_properties_add_button2(
        props,
        KEY_RESTORE.as_ptr().cast(),
        locale::label("RestoreAppearance", DESC_RESTORE),
        appearance::restore,
        data,
    );

    // Repair buttons: a wrong match has to be removable from the dialog the
    // user already has open, not from a command line while OBS keeps running.
    let _ = obs_properties_add_button2(
        props,
        KEY_FORGET.as_ptr() as *const c_char,
        locale::label("ForgetCurrent", DESC_FORGET),
        forget_current,
        data,
    );
    let _ = obs_properties_add_button2(
        props,
        KEY_ALLOW.as_ptr() as *const c_char,
        locale::label("AllowCurrent", DESC_ALLOW),
        allow_current,
        data,
    );
    props
}

/// Fill the Style list: no package first, then each of them by its folder name.
unsafe fn offer_packages(list: *mut c_void, packages: &[Package]) {
    let none = CString::new(locale::string("StyleNone", "None")).unwrap_or_default();
    obs_property_list_add_string(list, none.as_ptr(), EMPTY.as_ptr() as *const c_char);
    for package in packages {
        if let Ok(name) = CString::new(package.name.as_str()) {
            obs_property_list_add_string(list, name.as_ptr(), name.as_ptr());
        }
    }
}

/// Ask the worker to forget the playing track, then resolve it again.
unsafe extern "C" fn forget_current(
    _props: *mut c_void,
    _property: *mut c_void,
    data: *mut c_void,
) -> bool {
    guarded("forgetting a lyric", (), || {
        send_repair(data, Request::Forget)
    });
    true
}

/// Clear the refusals recorded for the playing track.
unsafe extern "C" fn allow_current(
    _props: *mut c_void,
    _property: *mut c_void,
    data: *mut c_void,
) -> bool {
    guarded("clearing refusals", (), || {
        send_repair(data, Request::Allow)
    });
    true
}

fn send_repair(data: *mut c_void, request: fn(lyra_resolve::TrackKey) -> Request) {
    let locked = unsafe { lock_source(data) };
    let Some(mut guard) = locked else {
        return;
    };
    let session = &mut guard.session;
    let Some(key) = session.last_key.clone() else {
        log::info("there is no track to repair yet");
        return;
    };
    if let Some(request_tx) = &session.request_tx {
        let _ = request_tx.send(request(key));
        // Show the lookup notice until the new answer arrives, so a stale line
        // does not linger over the new one.
        session.lookup = Lookup::Looking;
        session.lyrics = None;
    }
}

unsafe extern "C" fn source_update(data: *mut c_void, settings: *mut c_void) {
    guarded("taking the settings", (), || {
        let Some(mut guard) = lock_source(data) else {
            return;
        };
        let source = &mut *guard;
        let width = read_int(settings, KEY_WIDTH, source.width as i64) as u32;
        let height = read_int(settings, KEY_HEIGHT, source.height as i64) as u32;
        source.width = width.clamp(64, 7680);
        source.height = height.clamp(64, 4320);
        source.apply_settings(settings);

        if let Some(renderer) = &mut source.renderer {
            renderer.resize(source.width, source.height);
        }
    });
}

unsafe extern "C" fn source_tick(data: *mut c_void, _seconds: f32) {
    guarded("following the player", (), || {
        let Some(mut guard) = lock_source(data) else {
            return;
        };
        let source = &mut *guard;
        let out = source.session.tick();
        let now = Instant::now();
        source.take_cover(out, now);
        if !source.meters.is_empty()
            || source.theme.beat_glow > 0.0
            || source
                .theme
                .decorations
                .iter()
                .any(|d| d.motion.and_then(|m| m.band).is_some())
        {
            source.audio = Meter::tick(&mut source.meters, now);
        }
    });
}

unsafe extern "C" fn source_render(data: *mut c_void, effect: *mut c_void) {
    guarded("drawing the overlay", (), || {
        if let Some(mut guard) = lock_source(data) {
            guard.draw(effect);
        }
    });
}

unsafe fn read_bool(settings: *mut c_void, key: &[u8]) -> bool {
    if settings.is_null() {
        return false;
    }
    obs_data_get_bool(settings, key.as_ptr() as *const c_char)
}

unsafe fn read_int_raw(settings: *mut c_void, key: &[u8], fallback: i64) -> i64 {
    if settings.is_null() {
        return fallback;
    }
    obs_data_get_int(settings, key.as_ptr() as *const c_char)
}

unsafe fn read_string(settings: *mut c_void, key: &[u8]) -> String {
    if settings.is_null() {
        return String::new();
    }
    let text = obs_data_get_string(settings, key.as_ptr() as *const c_char);
    if text.is_null() {
        return String::new();
    }
    std::ffi::CStr::from_ptr(text)
        .to_string_lossy()
        .into_owned()
}

/// What OBS's font dialog stores: face, style, size and flags.
#[derive(Default)]
struct FontSpec {
    face: String,
    size: f32,
    bold: bool,
    italic: bool,
}

unsafe fn read_font(settings: *mut c_void, key: &[u8]) -> FontSpec {
    let mut spec = FontSpec::default();
    if settings.is_null() {
        return spec;
    }
    let font = obs_data_get_obj(settings, key.as_ptr() as *const c_char);
    if font.is_null() {
        return spec;
    }
    spec.face = read_string(font, FONT_FACE);
    let size = read_int_raw(font, FONT_SIZE, 0);
    spec.size = size.clamp(0, 2000) as f32;

    let style = read_string(font, FONT_STYLE);
    let flags = read_int_raw(font, FONT_FLAGS, 0);
    // OBS_FONT_BOLD = 1, OBS_FONT_ITALIC = 2.
    spec.bold = flags & 1 != 0 || style.contains("Bold");
    spec.italic = flags & 2 != 0 || style.contains("Italic");
    obs_data_release(font);
    spec
}

unsafe fn read_int(settings: *mut c_void, key: &[u8], fallback: i64) -> i64 {
    if settings.is_null() {
        return fallback;
    }
    let value = obs_data_get_int(settings, key.as_ptr() as *const c_char);
    if value > 0 {
        value
    } else {
        fallback
    }
}

// ---------------------------------------------------------------------------
// Module exports
// ---------------------------------------------------------------------------

/// `OBS_DECLARE_MODULE()` normally provides this; OBS refuses a module without it.
static MODULE_POINTER: std::sync::atomic::AtomicPtr<c_void> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

#[no_mangle]
pub extern "C" fn obs_module_set_pointer(module: *mut c_void) {
    MODULE_POINTER.store(module, std::sync::atomic::Ordering::SeqCst);
}

/// The struct layout and the `obs_module_ver` value target one OBS major
/// version. When the host reports another, the plugin writes the mismatch to
/// the OBS log.
unsafe fn report_host_version() {
    let version = obs_get_version_string();
    if version.is_null() {
        return;
    }
    let version = std::ffi::CStr::from_ptr(version)
        .to_string_lossy()
        .into_owned();
    if version.starts_with("30.") {
        return;
    }
    // Informational: the source struct is handed to obs_register_source_s with
    // its size, so a host newer than the SDK this was built against reads only
    // the fields it knows. 33.0.3 loads it unchanged.
    log::info(&format!(
        "built against OBS 30; host is {version}. The source ABI is unchanged, so this is informational."
    ));
}

#[no_mangle]
pub extern "C" fn obs_module_load() -> bool {
    guarded("loading the module", false, || unsafe {
        crate::spectrum::register();
        crate::spectrum::register_audio();
        // One line at load: which language answered, and an example, so a bug
        // report carries it and a missing translation is obvious.
        let sample = locale::string("Width", "Width");
        let missing = locale::string("NoticeMissing", "no synced lyrics found");
        log::info(&format!(
            "i18n: language={} Width={sample:?} NoticeMissing={missing:?}",
            crate::locale::language()
        ));

        if let Some(dir) = lyra_resolve::cache::obs_dir() {
            // Said once at load so the path is discoverable without a playing
            // track; the resolver worker uses the same directory.
            log::info(&format!("lyrics cached under {}", dir.display()));
        }

        // A user who installed no styles should see that in the log rather than
        // wonder why the list is empty.
        let packages = crate::style::packages();
        let directory = crate::style::directory()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "none".to_string());
        log::info(&format!(
            "styles: {} package(s) under {directory}",
            packages.len()
        ));
        for package in &packages {
            log::info(&format!("style available: {}", package.name));
        }

        if std::env::var_os("LYRA_OBS_PROPS_SELFTEST").is_some() {
            // Builds the dialog without a user, so the property code and the
            // button registration are exercised by a normal load.
            let props = source_properties(std::ptr::null_mut());
            if !props.is_null() {
                obs_properties_destroy(props);
            }
            log::info("properties self-test passed");
        }
        obs_register_source_s(&INFO.0, SOURCE_INFO_SIZE);
        report_host_version();
        true
    })
}

#[no_mangle]
pub extern "C" fn obs_module_unload() {
    guarded("unloading the module", (), || unsafe {
        crate::spectrum::unregister_audio();
    });
}

/// Must match the running libobs. 30.0.0 encodes as `(30 << 24) | 0`.
#[no_mangle]
pub extern "C" fn obs_module_ver() -> u32 {
    30 << 24
}

#[no_mangle]
pub extern "C" fn obs_module_author() -> *const c_char {
    AUTHOR.as_ptr() as *const c_char
}

#[no_mangle]
pub extern "C" fn obs_module_description() -> *const c_char {
    DESCRIPTION.as_ptr() as *const c_char
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyra_smtc::MediaInfo;
    use std::time::Duration;

    fn info(title: &str, artist: &str) -> MediaInfo {
        MediaInfo {
            title: title.to_string(),
            artist: artist.to_string(),
            album: String::new(),
            duration_ms: Some(200_000),
            app: "test".to_string(),
            has_art: false,
        }
    }

    /// Skipping to another song must not leave the previous words on screen.
    #[test]
    fn a_new_track_clears_the_lyric() {
        let mut session = Session::new();
        let (tx, rx) = mpsc::channel::<Request>();
        session.request_tx = Some(tx);
        session.lyrics = Some(Arc::new(Lyrics::new()));
        session.lookup = Lookup::Found;

        let mut out = TickOutput::default();
        session.on_session(&info("one", "artist"), &mut out);

        assert!(session.lyrics.is_none(), "the old lyric is gone");
        assert_eq!(session.lookup, Lookup::Looking);
        assert!(out.new_track);
        match rx.try_recv() {
            Ok(Request::Resolve(key)) => assert_eq!(key.title, "one"),
            other => panic!("expected a resolve request, got {other:?}"),
        }
    }

    /// Players republish metadata for the song that is already playing.
    #[test]
    fn a_repeat_of_the_same_track_keeps_the_lyric() {
        let mut session = Session::new();
        let (tx, rx) = mpsc::channel::<Request>();
        session.request_tx = Some(tx);

        let mut out = TickOutput::default();
        session.on_session(&info("one", "artist"), &mut out);
        let _ = rx.try_recv();

        session.lyrics = Some(Arc::new(Lyrics::new()));
        let mut out = TickOutput::default();
        session.on_session(&info("one", "artist"), &mut out);

        assert!(session.lyrics.is_some(), "the same track keeps its lyric");
        assert!(!out.new_track, "and does not reset the clock");
        assert!(rx.try_recv().is_err(), "and asks for nothing");
    }

    #[test]
    fn a_track_without_metadata_shows_nothing_and_asks_for_nothing() {
        let mut session = Session::new();
        let (tx, rx) = mpsc::channel::<Request>();
        session.request_tx = Some(tx);
        session.lyrics = Some(Arc::new(Lyrics::new()));

        let mut out = TickOutput::default();
        session.on_session(&info("", ""), &mut out);

        assert!(session.lyrics.is_none());
        assert_eq!(session.lookup, Lookup::Idle);
        assert!(rx.try_recv().is_err());
    }

    /// The settings of a source: its defaults, and what the test sets on top.
    struct Settings(*mut c_void);

    impl Settings {
        fn new() -> Self {
            unsafe {
                let data = obs_data_create();
                source_defaults(data);
                Settings(data)
            }
        }

        fn int(self, key: &[u8], value: i64) -> Self {
            unsafe { obs_data_set_int(self.0, key.as_ptr() as *const c_char, value) };
            self
        }

        fn bool(self, key: &[u8], value: bool) -> Self {
            unsafe { obs_data_set_bool(self.0, key.as_ptr() as *const c_char, value) };
            self
        }

        fn string(self, key: &[u8], value: &str) -> Self {
            let value = CString::new(value).unwrap();
            let key = key.as_ptr() as *const c_char;
            unsafe { obs_data_set_string(self.0, key, value.as_ptr()) };
            self
        }

        fn font_size(self, size: i64) -> Self {
            unsafe {
                let font = Settings(obs_data_create()).int(FONT_SIZE, size);
                obs_data_set_obj(self.0, KEY_FONT_SPEC.as_ptr() as *const c_char, font.0);
            }
            self
        }

        /// What OBS's font dialog stores when a face is picked.
        fn font(self, face: &str, style: &str, flags: i64, size: i64) -> Self {
            unsafe {
                let font = Settings(obs_data_create())
                    .string(FONT_FACE, face)
                    .string(FONT_STYLE, style)
                    .int(FONT_FLAGS, flags)
                    .int(FONT_SIZE, size);
                obs_data_set_obj(self.0, KEY_FONT_SPEC.as_ptr() as *const c_char, font.0);
            }
            self
        }

        /// The source these settings give, with `package` selected.
        fn source(&self, package: Option<&(Style, PathBuf)>) -> Inner {
            let mut inner = Inner::new(DEFAULT_WIDTH as u32, DEFAULT_HEIGHT as u32);
            unsafe {
                inner.apply_settings(self.0);
                inner.apply_look(self.0, package);
            }
            inner
        }
    }

    impl Drop for Settings {
        fn drop(&mut self) {
            unsafe { obs_data_release(self.0) };
        }
    }

    /// A folder of this test's own.
    fn folder(label: &str) -> PathBuf {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("obs-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn shipped(name: &str) -> (Style, PathBuf) {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../styles")
            .join(name);
        let style = Style::from_path(directory.join("style.json")).expect("a shipped style");
        (style, directory)
    }

    /// A one-colour cover, as the bytes a player would publish.
    fn cover(r: u8, g: u8, b: u8) -> Vec<u8> {
        lyra_render::png::encode(8, 8, &[r, g, b, 255].repeat(64))
    }

    /// What the dialog offers for a list setting, as libobs keeps it.
    #[test]
    fn the_dialog_lists_every_package_by_its_folder() {
        let package = |name: &str| Package {
            name: name.to_string(),
            manifest: PathBuf::from(name).join("style.json"),
        };
        unsafe {
            let props = source_properties(std::ptr::null_mut());
            let list = obs_properties_get(props, KEY_STYLE.as_ptr() as *const c_char);
            assert!(!list.is_null());
            let before = obs_property_list_item_count(list);
            assert!(before >= 1, "no package is an entry too");
            offer_packages(list, &[package("folia-night"), package("rose-garden")]);
            let offered: Vec<_> = (before..obs_property_list_item_count(list))
                .map(|index| obs_property_list_item_string(list, index))
                .map(|value| std::ffi::CStr::from_ptr(value).to_str().unwrap())
                .collect();
            assert_eq!(offered, ["", "folia-night", "rose-garden"]);
            obs_properties_destroy(props);
        }
    }

    #[test]
    fn a_package_is_found_by_its_folder() {
        log::tests::listen();
        let root = folder("packages");
        for (name, manifest) in [
            ("good-4711", r#"{"version":1,"name":"Good","pannel":{}}"#),
            ("broken-4711", "{"),
        ] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("style.json"), manifest).unwrap();
        }
        let packages = crate::style::packages_in(&root);
        let (style, directory) = load_package("good-4711", &packages).expect("it is there");
        assert_eq!(
            (style.name.as_str(), directory),
            ("Good", root.join("good-4711"))
        );
        assert!(load_package("broken-4711", &packages).is_none());
        assert!(load_package("gone-4711", &packages).is_none());
        for said in [
            "style good-4711: ",
            "style broken-4711 failed: ",
            "style gone-4711 is not installed",
        ] {
            let lines = log::tests::written(said);
            assert_eq!(lines.len(), 1, "{said}: {lines:?}");
            assert_eq!(lines[0].0, LOG_WARNING);
        }
        let _ = std::fs::remove_dir_all(&root);

        // The settings name one, or none.
        Settings::new().source(None);
        assert!(log::tests::written("style  is not installed").is_empty());
        Settings::new()
            .string(KEY_STYLE, "another-4711")
            .source(None);
        let lines = log::tests::written("style another-4711 is not installed");
        assert_eq!(lines.len(), 1, "{lines:?}");
    }

    #[test]
    fn side_a_replaces_only_the_meter_and_drops_it_on_a_style_change() {
        use lyra_scene::Cmd;
        log::tests::listen();
        let settings = Settings::new();
        let mut inner = settings.source(Some(&shipped("side-a")));
        let Some(renderer) = inner.renderer.as_ref() else {
            return;
        };
        assert_eq!(inner.meters.len(), 1);
        let metrics = renderer.metrics();
        let mut scene = Builder::new(&Lyrics::new(), &inner.theme, &metrics, 600, 300)
            .build(0, &mut Cursor::new());
        inner.meters[0].draw(&mut scene);
        assert!(scene
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Sprite { image: 0, .. })));
        assert!(!scene
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Sprite { image: 1, .. })));
        let baseline: Vec<_> = scene
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Rect { rect, .. } if rect.x > 540.0 => Some(rect),
                _ => None,
            })
            .collect();
        assert_eq!(baseline.len(), 10);
        assert!(baseline.iter().all(|r| r.y < 150.0 && r.bottom() > 150.0));
        unsafe { inner.apply_look(settings.0, Some(&shipped("rose-garden"))) };
        assert!(inner.meters.is_empty());
    }

    #[test]
    fn a_package_brings_its_own_pictures() {
        log::tests::listen();
        let mut inner = Settings::new().source(Some(&shipped("rose-garden")));
        if inner.renderer.is_none() {
            eprintln!("no system font, skipping");
            return;
        }
        let frame = |inner: &mut Inner| {
            let (width, height) = (inner.width, inner.height);
            let renderer = inner.renderer.as_mut().unwrap();
            let metrics = renderer.metrics();
            let scene = Builder::new(&Lyrics::new(), &inner.theme, &metrics, width, height)
                .build(0, &mut Cursor::new());
            renderer.render(&scene);
            renderer.canvas().pixels.clone()
        };
        let without = |inner: &mut Inner| {
            inner.renderer.as_mut().unwrap().clear_sprites();
            frame(inner)
        };
        let with = frame(&mut inner);
        assert!(with != without(&mut inner), "the garland and the corsage");

        // Where another package has no picture, the one before does not show through.
        unsafe { inner.load_sprites(Some(&shipped("rose-garden"))) };
        assert!(with == frame(&mut inner));
        let other = r##"{"version":1,"panel":{"fill":"#102030"},"decorations":[
            {"image":"gone.png","anchor":"panel.top-left","size_px":[300,200]},
            {"image":"broken.png","anchor":"panel.top-right","size_px":[300,200]}]}"##;
        let other = (Style::from_json(other).unwrap(), folder("no-pictures"));
        assert_eq!(other.0.image_files().len(), 2);
        let (gone, broken) = (other.1.join("gone.png"), other.1.join("broken.png"));
        std::fs::write(&broken, "not a picture").unwrap();
        unsafe { inner.apply_look(Settings::new().0, Some(&other)) };
        let with = frame(&mut inner);
        assert!(with == without(&mut inner));
        let _ = std::fs::remove_dir_all(&other.1);

        // The log says which, and only then.
        let said = |text: String| {
            let lines = log::tests::written(&text);
            lines
                .iter()
                .filter(|(level, _)| *level == LOG_WARNING)
                .count()
        };
        assert_eq!(said(format!("cannot read {}: ", gone.display())), 1);
        let broken = broken.display();
        assert_eq!(said(format!("sprite {broken} did not decode")), 1);
        assert_eq!(said("vine.png".to_string()), 0, "it is fine");
    }

    /// A new source is narrow. Whichever package it shows, a long line stays
    /// between the margins, and so do its translation and the line after it.
    #[test]
    fn a_new_source_keeps_a_long_line_of_every_package_inside_its_margins() {
        use lyra_scene::{Cmd, Layer};
        use std::fmt::Write;

        const LONG: &str = "那些闪烁的灯火一盏一盏熄灭在远方的雨里";
        // The same words timed one by one, which moves the travelling emphasis.
        let mut timed = String::new();
        for (index, ch) in LONG.chars().enumerate() {
            let ms = 20_000 + index * 250;
            write!(timed, "<00:{:02}.{:02}>{ch}", ms / 1000, ms % 1000 / 10).unwrap();
        }
        let text = format!(
            "[00:01.00]{LONG}\n\
             [00:01.00]Those flickering lights go out one by one in the distant rain\n\
             [00:08.00]Every little star is calling out your name tonight\n\
             [00:20.00]{timed}<00:24.75>\n\
             [00:30.00]\n"
        );
        let lyrics = lyra_parse::parse(&text).unwrap();
        assert_eq!(
            lyrics.lines[2].syllables.len(),
            19,
            "timed by the character"
        );

        let styles = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../styles");
        let mut names: Vec<String> = std::fs::read_dir(styles)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().join("style.json").is_file())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert!(names.len() >= 8, "{names:?}");

        for name in std::iter::once(None).chain(names.iter().map(Some)) {
            let package = name.map(|name| shipped(name));
            let inner = Settings::new().source(package.as_ref());
            let (width, height) = (inner.width, inner.height);
            assert_eq!((width, height), (600, 300));
            let Some(renderer) = inner.renderer.as_ref() else {
                eprintln!("no system font, skipping");
                return;
            };
            let metrics = renderer.metrics();
            let margin = inner.theme.margin_px;
            let room = (margin - 0.5)..=(width as f32 - margin + 0.5);
            // The Chinese line with its translation and the English line after
            // it, the English line, and the emphasis near both ends of a line.
            for at in [3_000, 10_000, 21_000, 24_600] {
                let scene = Builder::new(&lyrics, &inner.theme, &metrics, width, height)
                    .build(at, &mut Cursor::new());
                let glyphs: Vec<_> = scene
                    .cmds
                    .iter()
                    .filter_map(|cmd| match cmd {
                        Cmd::Glyph {
                            rect,
                            layer: Layer::Text | Layer::Translation,
                            ..
                        } => Some(*rect),
                        _ => None,
                    })
                    .collect();
                assert!(glyphs.len() >= 19, "{name:?} at {at}: the line is drawn");
                for rect in glyphs {
                    assert!(
                        room.contains(&rect.x) && room.contains(&rect.right()),
                        "{name:?} at {at}: {rect:?} is outside {room:?}"
                    );
                }
            }
            // The garland and the corsage were drawn for a frame of 1200 by 300;
            // in this one they are half as large.
            if name.map(String::as_str) == Some("rose-garden") {
                let scene = Builder::new(&Lyrics::new(), &inner.theme, &metrics, width, height)
                    .build(0, &mut Cursor::new());
                let sizes: Vec<_> = scene
                    .cmds
                    .iter()
                    .filter_map(|cmd| match cmd {
                        Cmd::Sprite { rect, .. } => Some((rect.w, rect.h)),
                        _ => None,
                    })
                    .collect();
                assert_eq!(sizes, [(170.0, 119.0), (115.0, 79.0)]);
            }
        }
    }

    #[test]
    fn a_source_has_the_size_of_its_settings() {
        let size = |source: *mut c_void| unsafe {
            let size = (source_width(source), source_height(source));
            let inner = lock_source(source).unwrap();
            if let Some(renderer) = &inner.renderer {
                let canvas = renderer.canvas();
                assert_eq!((canvas.width, canvas.height), size);
            }
            (size, inner.theme.font_px)
        };
        // A new source, which has nothing but the defaults.
        let source = unsafe { source_create(Settings::new().0, std::ptr::null_mut()) };
        assert_eq!(size(source).0, (600, 300));
        unsafe { source_destroy(source) };

        let settings = Settings::new().int(KEY_WIDTH, 640).int(KEY_HEIGHT, 200);
        let source = unsafe { source_create(settings.0, std::ptr::null_mut()) };
        assert_eq!(size(source), ((640, 200), 22.0));
        for (asked, gets) in [((800, 300), (800, 300)), ((9999, 1), (7680, 64))] {
            let settings = Settings::new()
                .int(KEY_WIDTH, asked.0)
                .int(KEY_HEIGHT, asked.1);
            unsafe { source_update(source, settings.0) };
            let font_px = (gets.1 as f32 * 0.11).max(16.0);
            assert_eq!(
                size(source),
                (gets, font_px),
                "the text goes with the height"
            );
        }
        unsafe { source_destroy(source) };
    }

    /// Without a graphics context libobs makes no texture, and the frame is ready.
    #[test]
    fn obs_gets_every_pixel_of_a_frame() {
        let settings = Settings::new()
            .bool(KEY_TRANSPARENT, false)
            .int(KEY_BACKGROUND, 0x33_2211);
        let mut inner = settings.source(None);
        if inner.renderer.is_none() {
            eprintln!("no system font, skipping");
            return;
        }
        unsafe { inner.draw(std::ptr::null_mut()) };
        assert_eq!(inner.bgra.len(), (inner.width * inner.height * 4) as usize);
        assert_eq!(inner.bgra[..4], [0x33, 0x22, 0x11, 255], "the corner");
    }

    #[test]
    fn the_buttons_of_the_dialog_are_for_the_playing_track() {
        log::tests::listen();
        let nothing = std::ptr::null_mut();
        let source = unsafe { source_create(Settings::new().0, nothing) };
        let session = |act: &mut dyn FnMut(&mut Session)| {
            act(&mut unsafe { lock_source(source) }.unwrap().session)
        };
        let (tx, requests) = mpsc::channel::<Request>();
        session(&mut |session| session.request_tx = Some(tx.clone()));
        assert!(unsafe { forget_current(nothing, nothing, source) });
        assert!(requests.try_recv().is_err(), "nothing plays");
        let told = log::tests::written("there is no track to repair yet");
        assert_eq!(told.len(), 1, "{told:?}");

        session(&mut |session| {
            session.on_session(&info("a song", "x"), &mut TickOutput::default())
        });
        assert!(matches!(requests.try_recv(), Ok(Request::Resolve(_))));
        for button in [forget_current, allow_current] {
            session(&mut |session| {
                session.lyrics = Some(Arc::new(Lyrics::new()));
                session.lookup = Lookup::Found;
            });
            assert!(unsafe { button(nothing, nothing, source) });
            session(&mut |session| {
                assert!(session.lyrics.is_none(), "looked up again");
                assert_eq!(session.lookup, Lookup::Looking);
            });
        }
        let asked: Vec<_> = requests.try_iter().collect();
        match &asked[..] {
            [Request::Forget(forget), Request::Allow(allow)] => {
                assert_eq!(
                    (forget.title.as_str(), allow.title.as_str()),
                    ("a song", "a song")
                );
            }
            other => panic!("expected both repairs, got {other:?}"),
        }
        unsafe { source_destroy(source) };
    }

    #[test]
    fn a_new_source_is_transparent_and_centred() {
        let inner = Settings::new().source(None);
        assert!(inner.theme.center_vertically);
        assert_eq!(inner.theme.backdrop, None);
        assert!(!inner.theme.artwork);
        assert_eq!(inner.theme.font_px, 33.0, "from the height of the source");
        assert_eq!(inner.theme.sung, crate::color::from_bgr(DEFAULT_SUNG));

        // The translation goes with the text, in the size of the dialog too.
        let default = Theme::default();
        let proportion = default.translation_px / default.font_px;
        let larger = Settings::new().font_size(100).source(None);
        assert_eq!(larger.theme.font_px, 100.0);
        for theme in [&inner.theme, &larger.theme] {
            assert!((theme.translation_px / theme.font_px - proportion).abs() < 0.001);
        }
    }

    #[test]
    fn every_package_can_hide_and_restore_its_panel_without_losing_effects() {
        log::tests::listen();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../styles");
        for package in crate::style::packages_in(&root) {
            let name = &package.name;
            let selected = shipped(name);
            let style = &selected.0;
            let mut inner = Inner::new(600, 160);
            let settings = Settings::new()
                .bool(KEY_TRANSPARENT, true)
                .bool(KEY_ART_BACKDROP, true);
            unsafe { inner.apply_look(settings.0, Some(&selected)) };
            let mut expected = appearance::theme(160, Some(style));
            assert!(inner.background.is_none() && !inner.theme.artwork, "{name}");
            assert!(inner.theme.backdrop.is_none(), "{name}");
            assert_eq!(
                inner.theme.outline,
                style.transparent.outline.or(expected.outline),
                "{name} uses the overlay stroke or inherits the original"
            );
            assert_eq!(
                inner.theme.unsung,
                style.transparent.unsung.unwrap_or(expected.unsung),
                "{name}"
            );
            assert_eq!(
                inner.theme.translation,
                style
                    .transparent
                    .translation
                    .unwrap_or(expected.translation),
                "{name}"
            );
            assert_eq!(inner.theme.emit, expected.emit, "{name}");
            assert_eq!(
                inner.theme.decorations.len(),
                style.decorations.len(),
                "{name}"
            );
            if let Some(renderer) = inner.renderer.as_mut() {
                let metrics = renderer.metrics();
                let mut scene = Builder::new(&Lyrics::new(), &inner.theme, &metrics, 600, 160)
                    .build(0, &mut Cursor::new());
                for meter in &inner.meters {
                    meter.draw(&mut scene);
                }
                renderer.render(&scene);
                let center = (80 * 600 + 300) * 4;
                assert_eq!(
                    renderer.canvas().pixels[center + 3],
                    0,
                    "{name} covers the middle"
                );
            }
            for (i, sprite) in inner.theme.decorations.iter().enumerate() {
                let mut original = expected.decorations[i];
                if let Some(size) = style.decorations[i].transparent_size_px {
                    original.size_px = size;
                }
                assert_eq!(*sprite, original, "{name} sprite {i}");
            }
            let settings = settings
                .bool(KEY_TRANSPARENT, false)
                .bool(KEY_ART_BACKDROP, false);
            unsafe { inner.apply_look(settings.0, Some(&selected)) };
            expected.backdrop = Some(
                appearance::panel(&expected)
                    .unwrap_or_else(|| crate::color::from_bgr(DEFAULT_BACKGROUND)),
            );
            assert_eq!(
                inner.theme, expected,
                "{name} restores its original panel and sprites"
            );
        }
    }

    #[test]
    fn appearance_defaults_follow_styles_and_do_not_become_overrides() {
        let settings = Settings::new().int(KEY_OFFSET, 765).int(KEY_WIDTH, 890);
        let rose = shipped("rose-garden");
        let pink = shipped("pink-outline");
        let folia = shipped("folia-night");
        unsafe {
            let data = settings.0;
            for _ in 0..50 {
                appearance::defaults(data, Some(&pink.0));
                assert_eq!(read_font(data, KEY_FONT_SPEC).size, 58.0);
                appearance::defaults(data, Some(&rose.0));
                assert_eq!(read_font(data, KEY_FONT_SPEC).size, 46.0);
            }
            appearance::defaults(data, Some(&rose.0));
            assert!(!read_bool(data, KEY_TRANSPARENT));
            assert!(!read_bool(data, KEY_ART_BACKDROP));
            assert_eq!(read_font(data, KEY_FONT_SPEC).face, "Microsoft YaHei");
            assert_eq!(read_int_raw(data, KEY_SUNG, 0), 0x6B53E5);
            assert_eq!(read_int_raw(data, KEY_BACKGROUND, 0), 0x191014);
            assert!(!obs_data_has_user_value(
                data,
                KEY_TRANSPARENT.as_ptr().cast()
            ));
            assert!(!obs_data_has_user_value(
                data,
                KEY_FONT_SPEC.as_ptr().cast()
            ));
            appearance::defaults(data, Some(&pink.0));
            assert!(read_bool(data, KEY_TRANSPARENT));
            assert!(read_bool(data, KEY_OUTLINE));
            assert_eq!(read_font(data, KEY_FONT_SPEC).size, 58.0);

            let settings = settings
                .bool(KEY_TRANSPARENT, true)
                .bool(KEY_VERTICAL, true)
                .int(KEY_SUNG, 0xFF)
                .bool(KEY_OUTLINE, true)
                .font("Arial", "Bold", 1, 30);
            for _ in 0..50 {
                appearance::defaults(data, Some(&pink.0));
                appearance::defaults(data, Some(&folia.0));
            }
            assert!(read_bool(data, KEY_TRANSPARENT));
            assert!(read_bool(data, KEY_OUTLINE));
            assert_eq!(read_font(data, KEY_FONT_SPEC).face, "Arial");
            assert_eq!(read_int_raw(data, KEY_SUNG, 0), 0xFF);
            let settings = settings.string(KEY_STYLE, "folia-night");
            appearance::clear_overrides(data);
            appearance::defaults(data, Some(&folia.0));
            assert_eq!(read_string(settings.0, KEY_STYLE), "folia-night");
            assert_eq!(read_int_raw(data, KEY_WIDTH, 0), 890);
            assert_eq!(read_int_raw(data, KEY_OFFSET, 0), 765);
            assert!(read_bool(data, KEY_VERTICAL));
            assert!(!read_bool(data, KEY_OUTLINE));
            assert!(!read_bool(data, KEY_TRANSPARENT));
            assert_eq!(read_font(data, KEY_FONT_SPEC).size, 58.0);
            assert!(!obs_data_has_user_value(data, KEY_SUNG.as_ptr().cast()));
            let mut inner = Inner::new(890, 300);
            inner.apply_look(data, Some(&folia));
            assert_eq!(inner.theme.gradient, folia.0.to_theme(33.0).gradient);
            assert_eq!(inner.theme.backdrop, folia.0.panel.fill);
        }
    }

    #[test]
    fn the_dialog_disables_only_inactive_background_and_outline_options() {
        unsafe {
            let props = source_properties(std::ptr::null_mut());
            let property = |key: &[u8]| obs_properties_get(props, key.as_ptr().cast());
            let enabled = |key: &[u8]| obs_property_enabled(property(key));
            let settings = Settings::new();
            obs_properties_apply_settings(props, settings.0);
            assert!(enabled(KEY_SUNG) && enabled(KEY_FONT_SPEC) && enabled(KEY_TRANSPARENT));
            assert!(!enabled(KEY_ART_BACKDROP) && !enabled(KEY_BACKGROUND));
            assert!(!enabled(KEY_OUTLINE_PX) && !enabled(KEY_OUTLINE_COLOUR));
            let settings = settings
                .bool(KEY_TRANSPARENT, false)
                .bool(KEY_OUTLINE, true);
            assert!(obs_property_modified(property(KEY_TRANSPARENT), settings.0));
            assert!(obs_property_modified(property(KEY_OUTLINE), settings.0));
            assert!(enabled(KEY_ART_BACKDROP) && enabled(KEY_BACKGROUND));
            assert!(enabled(KEY_OUTLINE_PX) && enabled(KEY_OUTLINE_COLOUR));
            assert!(enabled(KEY_RESTORE));
            let settings = settings.bool(KEY_TRANSPARENT, true);
            assert!(obs_property_modified(property(KEY_TRANSPARENT), settings.0));
            assert!(!enabled(KEY_ART_BACKDROP) && !enabled(KEY_BACKGROUND));
            assert!(enabled(KEY_OUTLINE_COLOUR));
            obs_properties_destroy(props);
        }
    }

    #[test]
    fn a_package_is_not_painted_over_by_untouched_properties() {
        let package = shipped("folia-night");
        let inner = Settings::new().source(Some(&package));
        let alone = package.0.to_theme(33.0);
        assert_eq!(inner.theme.font_px, 58.0);
        assert_eq!(inner.theme.sung, alone.sung);
        assert_eq!(inner.theme.unsung, alone.unsung);
        assert_eq!(inner.theme.idle, alone.idle);
        assert!(inner.theme.gradient.is_some());
        assert_eq!(inner.theme.backdrop, package.0.panel.fill);
        assert!(inner.theme.backdrop.is_some());
        assert!(!inner.theme.artwork);
        assert!(inner.theme.center_vertically, "still its own rectangle");
    }

    #[test]
    fn vertical_text_is_a_switch_and_a_package_may_ask_for_it() {
        // A source without a package starts horizontal, and the checkbox asks
        // for vertical columns.
        let inner = Settings::new().source(None);
        assert_eq!(inner.theme.writing_mode, WritingMode::Horizontal);
        let inner = Settings::new().bool(KEY_VERTICAL, true).source(None);
        assert_eq!(inner.theme.writing_mode, WritingMode::Vertical);
        assert!(
            inner.theme.center_vertically,
            "the block centres in the source"
        );

        let package = |layout: &str| {
            let json = format!(r#"{{"version":1,"layout":{layout}}}"#);
            (Style::from_json(&json).unwrap(), PathBuf::new())
        };
        let vertical = package(r#"{"writing_mode":"vertical"}"#);
        let alone = Settings::new().source(Some(&vertical));
        assert_eq!(alone.theme.writing_mode, WritingMode::Vertical);
        // The switch left untouched leaves the package's layout in place, and
        // worked by hand it wins over the package both ways.
        let off = Settings::new()
            .bool(KEY_VERTICAL, false)
            .source(Some(&vertical));
        assert_eq!(off.theme.writing_mode, WritingMode::Horizontal);
        let horizontal = package("{}");
        let on = Settings::new()
            .bool(KEY_VERTICAL, true)
            .source(Some(&horizontal));
        assert_eq!(on.theme.writing_mode, WritingMode::Vertical);
    }

    #[test]
    fn the_font_comes_from_the_dialog_the_package_or_the_system() {
        let font_of =
            |settings: &Settings, package: Option<&(Style, PathBuf)>| settings.source(package).font;
        let Some(system) = FontSource::system() else {
            eprintln!("no system font, skipping");
            return;
        };
        let none = Settings::new();
        assert_eq!(font_of(&none, None), Some(system));

        // A weight alone is enough: no family means the system's, in bold.
        let package = shipped("bold-center");
        assert!(package.0.text.bold && package.0.text.family.is_none());
        let bold = FontSource::system_styled(true, false);
        assert_eq!(font_of(&none, Some(&package)), bold);

        let named = |text: &str| {
            let style = format!(r#"{{"version":1,"text":{text}}}"#);
            (Style::from_json(&style).unwrap(), PathBuf::new())
        };
        let package = named(r#"{"family":"Arial","italic":true,"fallback_family":"Yu Gothic"}"#);
        let arial = FontSource::styled("Arial", false, true).map(|source| {
            let source = source.with_fallback(Some("Yu Gothic"));
            assert!(source.italic);
            source
        });
        if arial.is_some() {
            assert_eq!(font_of(&none, Some(&package)), arial);
        }
        // One that is not installed: the system's, in the weight it asked for.
        let package = named(r#"{"family":"Definitely Not A Font 12345","bold":true}"#);
        assert_eq!(font_of(&none, Some(&package)), bold);
    }

    #[test]
    fn a_font_that_cannot_be_loaded_changes_nothing() {
        log::tests::listen();
        let mut inner = Settings::new().source(None);
        let Some(system) = inner.font.clone() else {
            eprintln!("no system font, skipping");
            return;
        };
        let folder = folder("fonts");
        let copy = |name: &str, bytes: Vec<u8>| {
            let path = folder.join(name);
            std::fs::write(&path, bytes).unwrap();
            FontSource::new(path.to_string_lossy())
        };
        let broken = copy("broken.ttf", b"not a font".to_vec());
        inner.apply_font(broken.clone());
        assert_eq!(inner.font, Some(system.clone()));
        assert!(inner.renderer.is_some(), "it draws with the one before");
        let lines = log::tests::written(&broken.path);
        let levels: Vec<_> = lines.iter().map(|(level, _)| *level).collect();
        assert_eq!(levels, [LOG_DEBUG, LOG_WARNING], "{lines:?}");

        // One that works is read once, however often the settings change.
        let good = FontSource {
            index: system.index,
            ..copy("good.ttf", std::fs::read(&system.path).unwrap())
        };
        inner.apply_font(good.clone());
        inner.apply_font(good.clone());
        assert_eq!(inner.font, Some(good.clone()));
        let lines = log::tests::written(&good.path);
        assert_eq!(lines.len(), 1, "{lines:?}");

        // A machine without a system font has a renderer once a font is picked, and
        // the cover may have come before.
        (inner.renderer, inner.font) = (None, None);
        inner.cover = Some(cover(220, 40, 40));
        inner.show_artwork();
        inner.apply_font(system);
        assert!(inner.renderer.as_ref().unwrap().has_artwork());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_property_the_user_changed_wins_over_the_package() {
        let package = shipped("folia-night");
        let alone = package.0.to_theme(33.0);

        let inner = Settings::new()
            .int(KEY_SUNG, 0x00_00FF)
            .font_size(116)
            .source(Some(&package));
        assert_eq!(inner.theme.sung, Color::rgb(1.0, 0.0, 0.0));
        assert_eq!(inner.theme.gradient, None, "it would hide the sung colour");
        assert_eq!(inner.theme.font_px, 116.0);
        assert_eq!(inner.theme.translation_px, alone.translation_px * 2.0);
        assert_eq!(inner.theme.romanization_px, alone.romanization_px * 2.0);
        assert_eq!(inner.theme.unsung, alone.unsung, "not touched");
        assert_eq!(inner.theme.idle, alone.idle, "not touched");
        assert_eq!(inner.theme.backdrop, package.0.panel.fill, "not touched");

        let inner = Settings::new()
            .int(KEY_UNSUNG, 0x00_FF00)
            .int(KEY_IDLE, 0xFF_0000)
            .source(Some(&package));
        assert_eq!(inner.theme.unsung, Color::rgb(0.0, 1.0, 0.0));
        let blue = Color::rgb(0.0, 0.0, 1.0);
        assert_eq!(inner.theme.idle, blue.with_alpha(alone.idle.a), "as faint");
        assert!(alone.idle.a < 1.0);
        assert_eq!(inner.theme.gradient, alone.gradient, "not touched");

        let inner = Settings::new()
            .bool(KEY_TRANSPARENT, true)
            .source(Some(&package));
        assert_eq!(inner.theme.backdrop, None, "the switch was worked");

        let opaque = Settings::new().bool(KEY_TRANSPARENT, false);
        let inner = opaque.source(Some(&package));
        assert_eq!(inner.theme.backdrop, package.0.panel.fill);
        assert!(
            !inner.theme.artwork,
            "opaque mode restores the package panel"
        );
        let inner = opaque.int(KEY_BACKGROUND, 0xFF_0000).source(Some(&package));
        assert_eq!(inner.theme.backdrop, Some(Color::rgb(0.0, 0.0, 1.0)));
    }

    #[test]
    fn the_outline_is_a_switch_a_width_and_a_colour() {
        let white = Color::rgb(1.0, 1.0, 1.0);
        let red = Color::rgb(1.0, 0.0, 0.0);
        let outline = |settings: &Settings| settings.source(None).theme.outline;
        assert_eq!(outline(&Settings::new()), None, "off until switched on");
        let on = Settings::new().bool(KEY_OUTLINE, true);
        assert_eq!(
            outline(&on),
            Some(Outline {
                px: 2.0,
                color: white
            })
        );
        let red_five = on.int(KEY_OUTLINE_PX, 5).int(KEY_OUTLINE_COLOUR, 0x00_00FF);
        assert_eq!(
            outline(&red_five),
            Some(Outline {
                px: 5.0,
                color: red
            })
        );
        // A width or a colour alone draws nothing.
        let alone = Settings::new()
            .int(KEY_OUTLINE_PX, 5)
            .int(KEY_OUTLINE_COLOUR, 0x00_00FF);
        assert_eq!(outline(&alone), None);
        let wide = Settings::new()
            .bool(KEY_OUTLINE, true)
            .int(KEY_OUTLINE_PX, 500);
        assert_eq!(outline(&wide).map(|outline| outline.px), Some(20.0));
    }

    #[test]
    fn a_package_keeps_its_outline_until_the_dialog_changes_it() {
        let red = Color::rgb(1.0, 0.0, 0.0);
        let pink = shipped("pink-outline");
        let own = pink.0.text.outline.expect("pink-outline has a stroke");
        assert!(own.px > 0.0 && own.color.a > 0.0);
        let outline = |settings: Settings| {
            settings
                .bool(KEY_TRANSPARENT, false)
                .source(Some(&pink))
                .theme
                .outline
        };
        assert_eq!(outline(Settings::new()), Some(own), "untouched");
        let recoloured = Settings::new().int(KEY_OUTLINE_COLOUR, 0x00_00FF);
        assert_eq!(outline(recoloured), Some(Outline { color: red, ..own }));
        let wider = Settings::new().int(KEY_OUTLINE_PX, 6);
        assert_eq!(outline(wider), Some(Outline { px: 6.0, ..own }));
        let on = Settings::new().bool(KEY_OUTLINE, true);
        assert_eq!(outline(on), Some(own), "its own, switched on");
        let off = Settings::new().bool(KEY_OUTLINE, false);
        assert_eq!(outline(off), None, "the switch was worked");

        // Switched on, a package without a stroke gets the dialog's: bold-center
        // has none, and the one of focus-emphasis cannot be seen.
        for name in ["bold-center", "focus-emphasis"] {
            let package = shipped(name);
            let on = Settings::new()
                .bool(KEY_TRANSPARENT, false)
                .bool(KEY_OUTLINE, true)
                .int(KEY_OUTLINE_COLOUR, 0x00_00FF);
            let theme = on.source(Some(&package)).theme;
            assert_eq!(
                theme.outline,
                Some(Outline {
                    px: 2.0,
                    color: red
                }),
                "{name}"
            );
            let colour = Settings::new()
                .bool(KEY_TRANSPARENT, false)
                .int(KEY_OUTLINE_COLOUR, 0x00_00FF);
            let theme = colour.source(Some(&package)).theme;
            let drawn = theme.outline.map_or(false, |outline| outline.px > 0.0);
            assert!(!drawn, "{name}: a colour alone draws nothing");
        }
    }

    #[test]
    fn overlay_contrast_tracks_the_dialog_and_keeps_user_overrides() {
        let package = shipped("folia-night");
        let stroke = package.0.transparent.outline.unwrap();
        let settings = Settings::new().bool(KEY_TRANSPARENT, true);
        unsafe {
            // The dialog refresh picks up the transparent variant.
            let live = Settings::new().bool(KEY_TRANSPARENT, true);
            let props = source_properties(std::ptr::null_mut());
            assert!(appearance::refresh(props, live.0, Some(&package.0)));
            assert!(read_bool(live.0, KEY_OUTLINE));
            assert_eq!(
                read_int_raw(live.0, KEY_OUTLINE_COLOUR, 0),
                crate::color::to_bgr(stroke.color)
            );
            obs_properties_destroy(props);
            appearance::defaults(settings.0, Some(&package.0));
            assert!(read_bool(settings.0, KEY_OUTLINE));
            assert_eq!(
                read_int_raw(settings.0, KEY_OUTLINE_COLOUR, 0),
                crate::color::to_bgr(stroke.color)
            );
        }
        let settings = settings.int(KEY_UNSUNG, 0x0000FF).bool(KEY_OUTLINE, false);
        let theme = settings.source(Some(&package)).theme;
        assert_eq!(theme.unsung, Color::rgb(1.0, 0.0, 0.0));
        assert!(theme.outline.is_none());
        let settings = settings.bool(KEY_TRANSPARENT, false);
        unsafe {
            appearance::defaults(settings.0, Some(&package.0));
            assert!(!read_bool(settings.0, KEY_OUTLINE));
            assert_eq!(read_int_raw(settings.0, KEY_UNSUNG, 0), 0x0000FF);
        }
    }

    #[test]
    fn bold_in_the_font_dialog_holds_for_a_family_named_in_chinese() {
        let Some(bold) = FontSource::styled("Microsoft YaHei", true, false) else {
            eprintln!("Microsoft YaHei is not installed, skipping");
            return;
        };
        // OBS on a Chinese desktop stores the family the way the dialog shows it.
        if FontSource::named("微软雅黑").is_none() {
            eprintln!("this Windows does not match Chinese family names, skipping");
            return;
        }
        let picked = Settings::new().font("微软雅黑", "Bold", 1, 56);
        for package in [None, Some(shipped("pink-outline"))] {
            let inner = picked.source(package.as_ref());
            let name = package.as_ref().map(|(style, _)| style.name.clone());
            assert_eq!(inner.font, Some(bold.clone()), "{name:?}");
            assert_eq!(inner.theme.font_px, 56.0, "{name:?}");
        }
        // SimHei has no bold face: its one file, which the renderer thickens.
        if let Some(simhei) = FontSource::named("SimHei") {
            let inner = Settings::new().font("黑体", "Bold", 1, 56).source(None);
            let font = inner.font.expect("a font");
            assert_eq!((font.path, font.bold), (simhei.path, true));
        }
    }

    #[test]
    fn the_artwork_hides_the_background_colour() {
        let settings = Settings::new()
            .bool(KEY_TRANSPARENT, false)
            .int(KEY_BACKGROUND, 0xFF_0000);
        let mut inner = settings.source(None);
        if inner.renderer.is_none() {
            eprintln!("no system font, skipping");
            return;
        }
        // The colour of the middle of the frame, as blue, green, red.
        let middle = |inner: &mut Inner| {
            let (width, height) = (inner.width, inner.height);
            let renderer = inner.renderer.as_mut().unwrap();
            let metrics = renderer.metrics();
            let scene = Builder::new(&Lyrics::new(), &inner.theme, &metrics, width, height)
                .build(0, &mut Cursor::new());
            renderer.render(&scene);
            let pixel = ((height / 2 * width + width / 2) * 4) as usize;
            renderer.canvas().pixels[pixel..pixel + 3].to_vec()
        };
        assert_eq!(middle(&mut inner), [255, 0, 0], "no cover, the colour");

        inner.cover = Some(cover(220, 40, 40));
        inner.show_artwork();
        let shown = middle(&mut inner);
        assert!(shown[2] > shown[0], "the red cover, not blue: {shown:?}");

        // Turning the artwork off brings the colour back.
        let settings = settings.bool(KEY_ART_BACKDROP, false);
        unsafe { inner.apply_settings(settings.0) };
        assert_eq!(middle(&mut inner), [255, 0, 0]);
    }

    #[test]
    fn a_cover_does_not_outlive_its_track() {
        let settings = Settings::new().bool(KEY_ACCENT, true);
        let mut inner = settings.source(None);
        if inner.renderer.is_none() {
            eprintln!("no system font, skipping");
            return;
        }
        let has_artwork = |inner: &Inner| inner.renderer.as_ref().unwrap().has_artwork();
        let configured = crate::color::from_bgr(DEFAULT_SUNG);
        let new_track = || TickOutput {
            artwork: None,
            new_track: true,
        };
        let new_cover = |r, g, b| TickOutput {
            artwork: Some(cover(r, g, b)),
            new_track: false,
        };
        let start = Instant::now();

        inner.take_cover(new_track(), start);
        inner.take_cover(new_cover(220, 40, 40), start);
        assert!(has_artwork(&inner));
        let red = inner.theme.sung;
        assert!(red.r > red.b && red != configured);

        // The next track has a cover too, a moment later: nothing flashes.
        let next = start + Duration::from_secs(60);
        inner.take_cover(new_track(), next);
        inner.take_cover(TickOutput::default(), next + COVER_WAIT / 2);
        assert_eq!(inner.theme.sung, red);
        inner.take_cover(new_cover(40, 40, 220), next + COVER_WAIT / 2);
        assert!(inner.theme.sung.b > inner.theme.sung.r);
        inner.take_cover(TickOutput::default(), next + COVER_WAIT * 2);
        assert!(has_artwork(&inner), "it is this track's own");

        // The one after that has none.
        let last = next + Duration::from_secs(60);
        inner.take_cover(new_track(), last);
        assert!(has_artwork(&inner), "one may be on its way");
        let wait = COVER_WAIT - Duration::from_millis(1);
        inner.take_cover(TickOutput::default(), last + wait);
        assert!(has_artwork(&inner));
        inner.take_cover(TickOutput::default(), last + COVER_WAIT);
        assert!(!has_artwork(&inner));
        assert_eq!(inner.theme.sung, configured, "nor does its colour stay");

        // A new track brings a cover of its own.
        inner.take_cover(new_cover(220, 40, 40), last + COVER_WAIT * 2);
        inner.take_cover(TickOutput::default(), last + COVER_WAIT * 4);
        assert!(has_artwork(&inner));
    }

    #[test]
    fn a_tick_takes_over_what_the_player_published() {
        let source = unsafe { source_create(Settings::new().0, std::ptr::null_mut()) };
        let (session, player) = session_with_events();
        unsafe { lock_source(source) }.unwrap().session = session;
        player
            .send(lyra_smtc::Event::Session(info("a song", "x")))
            .unwrap();
        let bytes = cover(220, 40, 40);
        let id = "a song|x".to_string();
        player
            .send(lyra_smtc::Event::Artwork { id, bytes })
            .unwrap();
        unsafe { source_tick(source, 0.016) };
        let inner = unsafe { lock_source(source) }.unwrap();
        assert!(inner.session.last_key.is_some());
        let renderer = inner.renderer.as_ref();
        assert!(renderer.map_or(true, Renderer::has_artwork));
        drop(inner);
        unsafe { source_destroy(source) };
    }

    #[test]
    fn the_sung_colour_comes_from_the_cover_when_asked() {
        log::tests::listen();
        // 1.2.0 had a field for a file to show when the player publishes no cover. A
        // scene saved then still names it, and the dialog cannot clear it any more.
        let folder = folder("artwork");
        let path = folder.join("blue.png");
        std::fs::write(&path, cover(40, 40, 220)).unwrap();
        let settings = Settings::new()
            .bool(KEY_ACCENT, true)
            .string(b"art\0", &path.to_string_lossy());
        let mut inner = settings.source(None);
        let _ = std::fs::remove_dir_all(&folder);
        if inner.renderer.is_none() {
            eprintln!("no system font, skipping");
            return;
        }
        let has_artwork = |inner: &Inner| inner.renderer.as_ref().unwrap().has_artwork();
        let configured = crate::color::from_bgr(DEFAULT_SUNG);
        assert!(!has_artwork(&inner), "the file is not read");
        assert_eq!(inner.theme.sung, configured);

        inner.cover = Some(cover(220, 40, 40));
        inner.show_artwork();
        assert!(inner.theme.sung.r > inner.theme.sung.b, "the cover is red");
        // Any change of settings keeps it.
        unsafe { inner.apply_settings(settings.0) };
        assert!(inner.theme.sung.r > inner.theme.sung.b);
        assert!(log::tests::written("the cover did not decode").is_empty());

        // One that is not a picture is like none, and the log says so.
        inner.cover = Some(vec![b'?'; 4711]);
        inner.show_artwork();
        assert!(!has_artwork(&inner));
        assert_eq!(inner.theme.sung, configured);
        let told = log::tests::written("the cover did not decode (4711 bytes)");
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].0, LOG_WARNING);

        // Where the property is off, the cover does not decide.
        inner.cover = Some(cover(220, 40, 40));
        inner.show_artwork();
        let settings = settings.bool(KEY_ACCENT, false);
        unsafe { inner.apply_settings(settings.0) };
        assert!(has_artwork(&inner));
        assert_eq!(inner.theme.sung, configured);
    }

    /// The names of a dialog's properties, from the top.
    unsafe fn property_names(props: *mut c_void) -> Vec<String> {
        let mut names = Vec::new();
        let mut property = obs_properties_first(props);
        while !property.is_null() {
            let name = std::ffi::CStr::from_ptr(obs_property_name(property));
            names.push(name.to_string_lossy().into_owned());
            obs_property_next(&mut property);
        }
        names
    }

    /// Whether the cover gives the sung colour is a choice about that colour, so
    /// the dialog has the two together. It has no field for a picture of its own.
    #[test]
    fn the_dialog_has_the_cover_switch_under_the_sung_colour() {
        let names = unsafe {
            let props = source_properties(std::ptr::null_mut());
            let names = property_names(props);
            obs_properties_destroy(props);
            names
        };
        let at = |name: &str| names.iter().position(|named| named == name);
        let sung = at("sung").expect("a sung colour");
        assert_eq!(at("accent"), Some(sung + 1), "{names:?}");
        assert_eq!(at("art"), None, "{names:?}");
        assert!(
            at("art_backdrop").is_some(),
            "the cover can still be the background"
        );
    }

    /// A session whose results the test sends itself: no watcher, no network.
    fn session_with_results() -> (Session, Sender<Answer>) {
        let mut session = Session::new();
        session.started = true;
        let (tx, rx) = mpsc::channel::<Answer>();
        session.result_rx = Some(rx);
        (session, tx)
    }

    /// A session whose player is the test.
    fn session_with_events() -> (Session, Sender<lyra_smtc::Event>) {
        let mut session = Session::new();
        session.started = true;
        let (tx, rx) = mpsc::channel::<lyra_smtc::Event>();
        session.events = Some(rx);
        (session, tx)
    }

    #[test]
    fn a_picture_belongs_to_the_track_it_came_after() {
        let (mut session, player) = session_with_events();
        let mut tick = |events: Vec<lyra_smtc::Event>| {
            for event in events {
                player.send(event).unwrap();
            }
            let out = session.tick();
            (out.new_track, out.artwork)
        };
        let track = |title: &str| lyra_smtc::Event::Session(info(title, "artist"));
        let picture = |byte| lyra_smtc::Event::Artwork {
            id: String::new(),
            bytes: vec![byte],
        };
        assert_eq!(tick(vec![track("one"), picture(1)]), (true, Some(vec![1])));
        assert_eq!(tick(vec![]), (false, None));
        assert_eq!(tick(vec![picture(2)]), (false, Some(vec![2])));
        assert_eq!(tick(vec![picture(3), track("two")]), (true, None));
        // An album that comes late is no other track.
        let mut late = info("two", "artist");
        late.album = "album".to_string();
        assert_eq!(
            tick(vec![picture(4), lyra_smtc::Event::Session(late)]),
            (false, Some(vec![4]))
        );
        assert_eq!(
            tick(vec![picture(5), lyra_smtc::Event::Closed]),
            (true, None)
        );
    }

    #[test]
    fn a_player_that_closes_takes_its_words_along() {
        let (mut session, player) = session_with_events();
        let (tx, requests) = mpsc::channel::<Request>();
        session.request_tx = Some(tx);
        for _ in 0..2 {
            player
                .send(lyra_smtc::Event::Session(info("song", "artist")))
                .unwrap();
            assert!(session.tick().new_track);
            assert_eq!(requests.try_iter().count(), 1, "looked up every time");
            session.lyrics = found("the words").map(|found| Arc::new(found.lyrics));
            session.lookup = Lookup::Found;
            assert_eq!(session.notice(), None);

            player.send(lyra_smtc::Event::Closed).unwrap();
            assert!(session.tick().new_track, "the cover goes as well");
            assert_eq!(on_screen(&session), None);
            assert_eq!(session.lookup, Lookup::Idle);
            assert_eq!(session.notice(), Lookup::Idle.notice());
        }

        // OBS ticks rarely while it loads, so one tick may see all of it.
        let events = [
            lyra_smtc::Event::Session(info("song", "artist")),
            lyra_smtc::Event::Closed,
        ];
        events
            .into_iter()
            .for_each(|event| player.send(event).unwrap());
        assert!(session.tick().new_track);
        assert_eq!(session.lookup, Lookup::Idle);
        assert_eq!(session.last_key, None);

        // One that cannot be followed is in the log.
        log::tests::listen();
        let problem = "no access, 4711".to_string();
        player.send(lyra_smtc::Event::Error(problem)).unwrap();
        session.tick();
        let told = log::tests::written("cannot follow the media player: no access, 4711");
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].0, LOG_WARNING);
    }

    #[test]
    fn the_words_follow_the_player_and_the_offset() {
        let mut inner = Settings::new().int(KEY_OFFSET, -700).source(None);
        assert_eq!(inner.session.position_ms(), 0, "nothing plays yet");
        let (events, player) = session_with_events();
        inner.session.started = true;
        inner.session.events = events.events;
        let mut report = |position_ms: i64, age_ms: i64, playing: bool| {
            let event = lyra_smtc::Event::Position {
                position_ms,
                updated_filetime: lyra_smtc::filetime_now() - age_ms * 10_000,
                playing,
                rate: 1.0,
            };
            player.send(event).unwrap();
            inner.session.tick();
            inner.session.position_ms()
        };
        // What the player said three seconds ago is three seconds old.
        let now = report(42_000, 3_000, true);
        assert!((44_300..46_000).contains(&now), "{now}");
        assert_eq!(report(60_000, 3_000, false), 59_300);
    }

    #[test]
    fn what_somebody_listens_to_is_in_the_log_for_verbose_only() {
        log::tests::listen();
        let (mut session, results) = session_with_results();
        let mut out = TickOutput::default();
        session.on_session(&info("Private Song", "Private Singer"), &mut out);
        let key = session.last_key.clone().expect("a key");
        results.send((key.clone(), found("Private words"))).unwrap();
        results.send((key.clone(), None)).unwrap();
        session.tick();

        let dir = folder("verbose");
        let resolver = lyra_resolve::Resolver::new().with_cache_dir(&dir);
        prepare(&resolver, Request::Forget(key.clone()));
        prepare(&resolver, Request::Allow(key));
        let lines = log::tests::written("Private");
        assert!(
            lines.iter().all(|(level, _)| *level == LOG_DEBUG),
            "{lines:?}"
        );
        assert_eq!(lines.len(), 3, "{lines:?}");
        // What happened is there for everybody.
        for said in [
            "1 lines of lyrics from lrclib",
            "no lyrics found",
            "forgot the lyric, 0 refused",
            "cleared 0 refusal(s)",
        ] {
            let lines = log::tests::written(said);
            assert!(!lines.is_empty(), "{said}");
            assert!(lines.iter().all(|(level, _)| *level == LOG_INFO));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn found(text: &str) -> Option<lyra_resolve::Resolved> {
        let mut lyrics = Lyrics::new();
        lyrics.lines.push(lyra_model::Line::plain(text, 0, 10_000));
        Some(lyra_resolve::Resolved {
            lyrics,
            source: lyra_resolve::Source::LrclibExact,
            detail: String::new(),
            cache_error: None,
            raw: String::new(),
        })
    }

    fn on_screen(session: &Session) -> Option<&str> {
        let lyrics = session.lyrics.as_deref()?;
        lyrics.lines.first().map(|line| line.text.as_str())
    }

    #[test]
    fn a_late_answer_does_not_land_on_the_next_track() {
        let (mut session, results) = session_with_results();
        let mut out = TickOutput::default();
        session.on_session(&info("song A", "artist"), &mut out);
        let first = session.last_key.clone().expect("a key");
        // The listener skips before the lookup for A has ended.
        session.on_session(&info("song B", "artist"), &mut out);
        let second = session.last_key.clone().expect("a key");

        results.send((first.clone(), found("words of A"))).unwrap();
        session.tick();
        assert_eq!(on_screen(&session), None);
        assert_eq!(
            session.lookup,
            Lookup::Looking,
            "B is still being looked up"
        );

        results.send((second, found("words of B"))).unwrap();
        results.send((first, None)).unwrap();
        session.tick();
        assert_eq!(on_screen(&session), Some("words of B"));
        assert_eq!(session.lookup, Lookup::Found);
    }

    #[test]
    fn a_length_published_late_does_not_hide_the_words() {
        let (mut session, results) = session_with_results();
        let mut out = TickOutput::default();
        let mut early = info("song", "artist");
        early.duration_ms = None;
        session.on_session(&early, &mut out);
        let first = session.last_key.clone().expect("a key");
        session.on_session(&info("song", "artist"), &mut out);

        results.send((first, found("the words"))).unwrap();
        session.tick();
        assert_eq!(on_screen(&session), Some("the words"));
    }

    #[test]
    fn a_length_published_late_keeps_the_words_on_screen() {
        let (mut session, results) = session_with_results();
        let (tx, requests) = mpsc::channel::<Request>();
        session.request_tx = Some(tx);
        let mut early = info("song", "artist");
        early.duration_ms = None;
        session.on_session(&early, &mut TickOutput::default());
        let first = session.last_key.clone().expect("a key");
        results.send((first, found("the words"))).unwrap();
        session.tick();

        let mut out = TickOutput::default();
        session.on_session(&info("song", "artist"), &mut out);
        assert_eq!(on_screen(&session), Some("the words"));
        assert!(!out.new_track, "the cover stays as well");
        assert_eq!(requests.try_iter().count(), 2, "looked up again");

        // When the second lookup, which knows the length, finds nothing, the first
        // one's words were for another recording.
        let second = session.last_key.clone().expect("a key");
        results.send((second, None)).unwrap();
        session.tick();
        assert_eq!(on_screen(&session), None);
        assert_eq!(session.lookup, Lookup::Missing);
    }

    /// Knows one song, keeps every URL it was asked for, and breaks over "broken".
    struct OneSong(Arc<std::sync::Mutex<Vec<String>>>);

    impl lyra_resolve::HttpGet for OneSong {
        fn get(&self, url: &str) -> Result<lyra_resolve::Response, String> {
            self.0.lock().unwrap().push(url.to_string());
            assert!(!url.contains("broken"), "on purpose");
            let known = url.contains("/api/get") && url.contains("known");
            Ok(lyra_resolve::Response {
                status: if known { 200 } else { 404 },
                body: if known {
                    r#"{"id":1,"trackName":"known","artistName":"artist","duration":200.0,"syncedLyrics":"[00:01.00]words"}"#.into()
                } else {
                    String::new()
                },
            })
        }
    }

    /// Run the worker over `requests` and return the titles it answered for.
    fn answered(resolver: &lyra_resolve::Resolver, requests: Vec<Request>) -> Vec<String> {
        let (request_tx, request_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        for request in requests {
            request_tx.send(request).unwrap();
        }
        drop(request_tx);
        serve(resolver, &request_rx, &result_tx);
        drop(result_tx);
        result_rx.iter().map(|(key, _)| key.title).collect()
    }

    fn track(title: &str) -> lyra_resolve::TrackKey {
        lyra_resolve::TrackKey {
            duration_ms: Some(200_000),
            ..lyra_resolve::TrackKey::new(title, "artist")
        }
    }

    #[test]
    fn the_worker_skips_to_the_last_track_but_never_skips_a_repair() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("obs-worker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let urls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let resolver = lyra_resolve::Resolver::new()
            .with_cache_dir(&dir)
            .with_http(Box::new(OneSong(urls.clone())));

        let skipped = vec![
            Request::Resolve(track("first")),
            Request::Resolve(track("second")),
            Request::Resolve(track("known")),
        ];
        assert_eq!(answered(&resolver, skipped), ["known"]);
        assert!(
            urls.lock().unwrap().iter().all(|url| url.contains("known")),
            "the skipped songs were never asked for"
        );
        assert_eq!(resolver.disk_len(), 1);

        let repaired = vec![
            Request::Forget(track("known")),
            Request::Resolve(track("next")),
        ];
        assert_eq!(answered(&resolver, repaired), ["next"]);
        assert_eq!(resolver.disk_len(), 0, "the repair was carried out");
        assert!(resolver.is_rejected(
            &track("known"),
            lyra_resolve::Source::LrclibExact,
            "artist - known",
            "[00:01.00]words",
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lookup_that_panics_is_not_the_last_one() {
        let http = OneSong(Arc::new(std::sync::Mutex::new(Vec::new())));
        let resolver = lyra_resolve::Resolver::new().with_http(Box::new(http));
        let (request_tx, requests) = mpsc::channel();
        let (answer_tx, answers) = mpsc::channel();
        let worker = std::thread::spawn(move || serve(&resolver, &requests, &answer_tx));
        // Asked one after the other, or only the last would be looked up.
        for (title, known) in [("broken", false), ("known", true)] {
            request_tx.send(Request::Resolve(track(title))).unwrap();
            let (key, found) = answers.recv_timeout(Duration::from_secs(20)).unwrap();
            assert_eq!((key.title.as_str(), found.is_some()), (title, known));
        }
        // It ends when nobody waits for an answer any more.
        drop(answers);
        request_tx.send(Request::Resolve(track("known"))).unwrap();
        let start = Instant::now();
        while !worker.is_finished() && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(worker.is_finished());
        worker.join().unwrap();
    }
}
