//! The OBS source: lifecycle callbacks, SMTC session, and the `gs_*` upload.
//!
//! Rendering is deliberately dumb. The scene is rasterised into a BGRA canvas by
//! `lyra-render`, un-premultiplied and pushed into one `GS_DYNAMIC` texture, then
//! drawn with `obs_source_draw`. No effects, no shaders, no render targets: the
//! same pixels the standalone overlay shows.

#![allow(unsafe_code)]

use std::ffi::{c_char, c_void};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use lyra_clock::MediaClock;
use lyra_model::Cursor;
use lyra_parse::Lyrics;
use lyra_render::{FontSource, Renderer};
use lyra_scene::{Builder, Theme};

use crate::locale;
use crate::obs::*;

const ID: &[u8] = b"lyra_overlay_source\0";
const NAME: &[u8] = b"Lyra Overlay\0";
const KEY_WIDTH: &[u8] = b"width\0";
const KEY_HEIGHT: &[u8] = b"height\0";
const DESC_WIDTH: &[u8] = b"Width\0";
const DESC_HEIGHT: &[u8] = b"Height\0";
const AUTHOR: &[u8] = b"lyra\0";
const DESCRIPTION: &[u8] = b"Renders synced lyrics for the system media session\0";
const EMPTY: &[u8] = b"\0";
const KEY_ART: &[u8] = b"art\0";
const DESC_ART: &[u8] = b"Artwork file (PNG or JPEG, used when the player publishes none)\0";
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
/// Idle text is drawn at 55% alpha, so the property carries the hue only.
const DEFAULT_BACKGROUND: i64 = 0x0000_0000;

const DEFAULT_IDLE: i64 = 0xD1_BF_B8;
const KEY_FORGET: &[u8] = b"forget_current\0";
const DESC_FORGET: &[u8] = b"Forget the current lyric (it was the wrong song)\0";
const KEY_ALLOW: &[u8] = b"allow_current\0";
const DESC_ALLOW: &[u8] = b"Trust this track again (clear its refusals)\0";
const KEY_ACCENT: &[u8] = b"accent\0";
const KEY_TRANSPARENT: &[u8] = b"transparent\0";
const KEY_ART_BACKDROP: &[u8] = b"art_backdrop\0";
const DESC_ART_BACKDROP: &[u8] = b"Show the artwork as background\0";
const DESC_TRANSPARENT: &[u8] = b"Transparent background (no panel, no artwork)\0";
const KEY_BACKGROUND: &[u8] = b"background\0";
const KEY_STYLE: &[u8] = b"style\0";
const DESC_BACKGROUND: &[u8] = b"Background colour (hidden behind the artwork)\0";
const DESC_ACCENT: &[u8] = b"Take the sung colour from the artwork\0";
const DESC_STYLE: &[u8] = b"Style package (colours, panel, stroke, gradient and decorations)\0";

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
    inner: std::sync::Mutex<Inner>,
}

/// Everything a source owns.
struct Inner {
    width: u32,
    height: u32,
    theme: Theme,
    renderer: Option<Renderer>,
    bgra: Vec<u8>,
    texture: *mut c_void,
    texture_size: (u32, u32),
    art_path: String,
    family: String,
    accent: bool,
    transparent: bool,
    art_backdrop: bool,
    background: lyra_scene::Color,
    bold: bool,
    italic: bool,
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
    /// The track changed, so any previously applied art is stale.
    new_track: bool,
}

struct Session {
    watcher: Option<(lyra_smtc::Watcher, Receiver<lyra_smtc::Event>)>,
    request_tx: Option<Sender<Request>>,
    result_rx: Option<Receiver<Option<lyra_resolve::Resolved>>>,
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
    /// different identity acts: otherwise the words would blink away mid-line.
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

        self.last_key = Some(key.clone());
        self.lyrics = None;
        self.cursor = Cursor::new();
        self.lookup = if key.is_usable() {
            Lookup::Looking
        } else {
            Lookup::Idle
        };
        out.new_track = true;
        eprintln!("lyra-obs: session {:?} - {:?}", key.title, key.artist);
        if key.is_usable() {
            if let Some(request_tx) = &self.request_tx {
                let _ = request_tx.send(Request::Resolve(key));
            }
        }
    }

    fn spawn_resolver(&mut self) {
        let (request_tx, request_rx) = mpsc::channel::<Request>();
        let (result_tx, result_rx) = mpsc::channel::<Option<lyra_resolve::Resolved>>();
        let spawned = std::thread::Builder::new()
            .name("lyra-obs-resolve".into())
            .spawn(move || {
                let mut resolver = lyra_resolve::Resolver::new().with_network();
                // The plugin keeps its own cache, so repairing a lyric in OBS leaves
                // the desktop overlay alone and vice versa. The path needs no
                // configuration: it sits beside the standalone cache.

                if let Some(dir) = lyra_resolve::cache::obs_dir() {
                    let message = format!("lyrics cached under {}", dir.display());
                    if let Ok(text) = std::ffi::CString::new(message) {
                        unsafe {
                            blog(LOG_INFO, b"%s\0".as_ptr() as *const c_char, text.as_ptr());
                        }
                    }
                    resolver = resolver.with_cache_dir(dir);
                }
                while let Ok(request) = request_rx.recv() {
                    let found = match request {
                        Request::Resolve(key) => resolver.resolve(&key).ok().flatten(),
                        Request::Forget(key) => {
                            // Drop the wrong lyric and refuse it, then look again so
                            // the next best source can answer immediately.
                            let refused = resolver.forget(&key);
                            eprintln!(
                                "lyra-obs: forgot {} - {} ({refused:?})",
                                key.artist, key.title
                            );
                            resolver.resolve(&key).ok().flatten()
                        }
                        Request::Allow(key) => {
                            let needle = format!("{} - {}", key.title, key.artist);
                            let allowed = resolver.allow(&needle);
                            eprintln!("lyra-obs: allowed {} again ({allowed:?})", needle);
                            resolver.resolve(&key).ok().flatten()
                        }
                    };
                    if result_tx.send(found).is_err() {
                        break;
                    }
                }
            });
        if spawned.is_ok() {
            self.request_tx = Some(request_tx);
            self.result_rx = Some(result_rx);
        }
    }
    /// Start the watcher and the resolver worker on first use, so `create` stays
    /// cheap and a source that is never shown costs nothing.
    fn start(&mut self) {
        self.started = true;
        match lyra_smtc::Watcher::start() {
            Ok((watcher, events)) => self.watcher = Some((watcher, events)),
            Err(err) => eprintln!("lyra-obs: watcher failed: {err}"),
        }

        self.spawn_resolver();
    }

    fn tick(&mut self) -> TickOutput {
        if !self.started {
            self.start();
        }

        let mut out = TickOutput::default();
        let mut sessions = Vec::new();

        if let Some((_, events)) = &self.watcher {
            loop {
                match events.try_recv() {
                    Ok(lyra_smtc::Event::Session(info)) => sessions.push(info),
                    Ok(lyra_smtc::Event::Position {
                        position_ms,
                        updated_filetime,
                        playing,
                        rate,
                    }) => {
                        let age_us =
                            lyra_smtc::age_us_from(updated_filetime, lyra_smtc::filetime_now());
                        self.clock.observe_age(position_ms, age_us, playing, rate);
                    }
                    Ok(lyra_smtc::Event::Artwork { bytes, .. }) => out.artwork = Some(bytes),
                    Ok(lyra_smtc::Event::Closed) => {
                        self.lookup = Lookup::Idle;
                        self.lyrics = None;
                        self.last_key = None;
                    }
                    Ok(lyra_smtc::Event::Error(message)) => eprintln!("lyra-obs: smtc: {message}"),
                    Err(mpsc::TryRecvError::Empty) | Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
        }

        // Handled after the watcher borrow ends: a session event mutates state.
        for info in sessions {
            self.on_session(&info, &mut out);
        }

        if let Some(results) = &self.result_rx {
            while let Ok(found) = results.try_recv() {
                match found {
                    Some(found) => {
                        eprintln!(
                            "lyra-obs: resolved {} lines from {}",
                            found.lyrics.len(),
                            found.source.as_str()
                        );
                        self.lookup = Lookup::Found;
                        self.lyrics = Some(Arc::new(found.lyrics));
                        self.cursor = Cursor::new();
                    }
                    None => {
                        eprintln!("lyra-obs: no lyrics found");
                        self.lookup = Lookup::Missing;
                        self.lyrics = None;
                    }
                }
            }
        }

        out
    }

    /// What to draw when there is no line to show.
    /// Shift the lyric timeline without touching the player.
    fn set_offset(&mut self, offset_ms: i64) {
        self.clock.set_user_offset_ms(offset_ms);
    }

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

impl Inner {
    fn new(width: u32, height: u32) -> Self {
        let renderer =
            FontSource::system().and_then(|source| Renderer::new(width, height, &source).ok());
        let theme = Theme {
            font_px: (height as f32 * 0.11).clamp(16.0, 160.0),
            backdrop: None,
            // The source is its own rectangle, so the text block is centred in
            // it rather than hung from an anchor near the bottom.
            center_vertically: true,
            ..Theme::default()
        };
        Self {
            width,
            height,
            theme,
            renderer,
            bgra: Vec::new(),
            texture: std::ptr::null_mut(),
            texture_size: (0, 0),
            art_path: String::new(),
            family: String::new(),
            accent: false,
            transparent: true,
            art_backdrop: true,
            background: lyra_scene::Color::rgb(0.05, 0.06, 0.08),
            bold: false,
            italic: false,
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

        // The package is the base: it fills in everything the user has not
        // overridden below, which is the same precedence the DLL applies.
        let mut theme = Theme::default();
        let mut package: Option<(lyra_style::Style, std::path::PathBuf)> = None;
        let selected = read_int_raw(settings, KEY_STYLE, 0);
        if selected > 0 {
            let packages = crate::style::packages();
            if let Some(package_entry) = crate::style::package_at(&packages, selected) {
                match lyra_style::Style::from_path(&package_entry.manifest) {
                    Ok(style) => {
                        style.apply_to(&mut theme);
                        let directory = package_entry
                            .manifest
                            .parent()
                            .map(std::path::Path::to_path_buf)
                            .unwrap_or_default();
                        package = Some((style, directory));
                    }
                    Err(err) => {
                        let message = format!("style {} failed: {err}", package_entry.name);
                        if let Ok(text) = std::ffi::CString::new(message) {
                            blog(
                                LOG_WARNING,
                                b"%s\0".as_ptr() as *const c_char,
                                text.as_ptr(),
                            );
                        }
                    }
                }
            }
        }
        self.theme = theme;

        let spec = read_font(settings, KEY_FONT_SPEC);
        self.theme.font_px = if spec.size > 0.0 {
            spec.size
        } else {
            (self.height as f32 * 0.11).clamp(16.0, 160.0)
        };
        self.theme.sung = crate::color::from_bgr(read_int_raw(settings, KEY_SUNG, DEFAULT_SUNG));
        self.theme.unsung =
            crate::color::from_bgr(read_int_raw(settings, KEY_UNSUNG, DEFAULT_UNSUNG));
        self.theme.idle = crate::color::from_bgr(read_int_raw(settings, KEY_IDLE, DEFAULT_IDLE))
            .with_alpha(self.theme.idle.a);
        unsafe {
            let message = format!(
                "font: face={:?} size={} bold={} italic={}",
                spec.face, spec.size, spec.bold, spec.italic
            );
            if let Ok(text) = std::ffi::CString::new(message) {
                blog(LOG_INFO, b"%s\0".as_ptr() as *const c_char, text.as_ptr());
            }
        }
        self.apply_family(&spec.face, spec.bold, spec.italic);
        self.accent = read_bool(settings, KEY_ACCENT);
        self.transparent = read_bool(settings, KEY_TRANSPARENT);
        self.art_backdrop = read_bool(settings, KEY_ART_BACKDROP);
        self.background =
            crate::color::from_bgr(read_int_raw(settings, KEY_BACKGROUND, DEFAULT_BACKGROUND));

        // Three looks from two switches: nothing, the cover, or the colour. The
        // panel is drawn whenever the source is not transparent, so a track whose
        // player publishes no cover still gets a background; the artwork, when it
        // is drawn, simply covers it.
        self.theme.artwork = !self.transparent && self.art_backdrop;
        self.theme.backdrop = if self.transparent {
            None
        } else {
            Some(self.background)
        };

        // Decoration images live beside the manifest; a missing one is a log
        // line, not a failed update.
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        renderer.clear_sprites();
        if let Some((style, directory)) = package {
            for (index, image) in style.image_files().iter().enumerate() {
                let file = directory.join(image);
                match std::fs::read(&file) {
                    Ok(bytes) => {
                        if !renderer.set_sprite(index, &bytes) {
                            let message = format!("sprite {} did not decode", file.display());
                            if let Ok(text) = std::ffi::CString::new(message) {
                                blog(
                                    LOG_WARNING,
                                    b"%s\0".as_ptr() as *const c_char,
                                    text.as_ptr(),
                                );
                            }
                        }
                    }
                    Err(err) => {
                        let message = format!("cannot read {}: {err}", file.display());
                        if let Ok(text) = std::ffi::CString::new(message) {
                            blog(
                                LOG_WARNING,
                                b"%s\0".as_ptr() as *const c_char,
                                text.as_ptr(),
                            );
                        }
                    }
                }
            }
        }
    }

    /// Rebuild the renderer when the family changes, and keep the artwork.
    fn apply_family(&mut self, family: &str, bold: bool, italic: bool) {
        if self.family == family && self.bold == bold && self.italic == italic {
            return;
        }
        self.family = family.to_string();
        self.bold = bold;
        self.italic = italic;
        let source = if family.is_empty() {
            FontSource::system()
        } else {
            FontSource::styled(family, bold, italic)
        };
        let Some(source) = source else {
            eprintln!("lyra-obs: no font family {family:?}");
            return;
        };
        eprintln!("lyra-obs: font {}", source.path);
        let Ok(renderer) = Renderer::new(self.width, self.height, &source) else {
            eprintln!("lyra-obs: cannot load font {:?}", source.path);
            return;
        };
        self.renderer = Some(renderer);

        // The new renderer knows nothing about the old artwork.
        let art = self.art_path.clone();
        if !art.is_empty() {
            self.art_path.clear();
            self.apply_art(&art);
        }
    }

    /// Apply a fixed artwork file. Loading is skipped when the path is unchanged.
    fn apply_art(&mut self, path: &str) {
        if self.art_path == path {
            return;
        }
        self.art_path = path.to_string();
        if let Some(renderer) = &mut self.renderer {
            if path.is_empty() {
                renderer.set_artwork(None);
                return;
            }
            match std::fs::read(path) {
                Ok(bytes) => {
                    if !renderer.set_artwork(Some(&bytes)) {
                        eprintln!("lyra-obs: cannot decode artwork {path}");
                    }
                }
                Err(err) => eprintln!("lyra-obs: cannot read artwork {path}: {err}"),
            }
        }
    }

    /// Re-take the sung colour from the current artwork, or leave it alone
    /// when the property is off.
    fn refresh_accent(&mut self) {
        if !self.accent {
            return;
        }
        if let Some(renderer) = &self.renderer {
            if let Some(colour) = renderer.accent() {
                self.theme.sung = colour;
            }
        }
    }

    /// Rasterise and upload. Called inside the graphics context.
    unsafe fn draw(&mut self, effect: *mut c_void) {
        let now = self.session.position_ms();
        let Some(renderer) = &mut self.renderer else {
            return;
        };

        let notice = self.session.notice();
        let scene = {
            let empty = Lyrics::new();
            let document = self.session.lyrics.as_deref().unwrap_or(&empty);
            let metrics = renderer.metrics();
            let builder = Builder::new(document, &self.theme, &metrics, self.width, self.height)
                .with_notice(notice.as_deref());
            builder.build(now, &mut self.session.cursor)
        };
        renderer.render(&scene);

        let canvas = renderer.canvas();
        let (width, height) = (canvas.width, canvas.height);
        if width == 0 || height == 0 {
            return;
        }

        // libobs blends straight alpha; the canvas is premultiplied.
        self.bgra.resize((width * height * 4) as usize, 0);
        for (dst, src) in self
            .bgra
            .chunks_exact_mut(4)
            .zip(canvas.pixels.chunks_exact(4))
        {
            let alpha = src[3];
            if alpha == 0 {
                dst.fill(0);
                continue;
            }
            let scale = 255.0 / alpha as f32;
            dst[0] = (src[0] as f32 * scale).min(255.0) as u8;
            dst[1] = (src[1] as f32 * scale).min(255.0) as u8;
            dst[2] = (src[2] as f32 * scale).min(255.0) as u8;
            dst[3] = alpha;
        }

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
    NAME.as_ptr() as *const c_char
}

unsafe extern "C" fn source_create(settings: *mut c_void, _source: *mut c_void) -> *mut c_void {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let width = read_int(settings, KEY_WIDTH, 1280) as u32;
        let height = read_int(settings, KEY_HEIGHT, 300) as u32;
        let mut inner = Inner::new(width.clamp(64, 7680), height.clamp(64, 4320));
        inner.apply_settings(settings);
        inner.apply_art(&read_string(settings, KEY_ART));
        inner.refresh_accent();
        Box::into_raw(Box::new(Source {
            inner: std::sync::Mutex::new(inner),
        })) as *mut c_void
    }));
    result.unwrap_or(std::ptr::null_mut())
}

unsafe extern "C" fn source_destroy(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let source = Box::from_raw(data as *mut Source);
        let mut inner = source
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((mut watcher, _)) = inner.session.watcher.take() {
            watcher.stop();
        }
        if !inner.texture.is_null() {
            obs_enter_graphics();
            gs_texture_destroy(inner.texture);
            obs_leave_graphics();
        }
    }));
}

unsafe extern "C" fn source_width(data: *mut c_void) -> u32 {
    match lock_source(data) {
        Some(inner) => inner.width,
        None => 0,
    }
}

unsafe extern "C" fn source_height(data: *mut c_void) -> u32 {
    match lock_source(data) {
        Some(inner) => inner.height,
        None => 0,
    }
}

unsafe extern "C" fn source_defaults(settings: *mut c_void) {
    obs_data_set_default_int(settings, KEY_WIDTH.as_ptr() as *const c_char, 1280);
    obs_data_set_default_int(settings, KEY_HEIGHT.as_ptr() as *const c_char, 300);
    obs_data_set_default_string(
        settings,
        KEY_ART.as_ptr() as *const c_char,
        EMPTY.as_ptr() as *const c_char,
    );
    obs_data_set_default_int(settings, KEY_OFFSET.as_ptr() as *const c_char, 0);
    obs_data_set_default_int(settings, KEY_STYLE.as_ptr() as *const c_char, 0);
    let font = obs_data_create();
    if !font.is_null() {
        obs_data_set_string(
            font,
            FONT_FACE.as_ptr() as *const c_char,
            EMPTY.as_ptr() as *const c_char,
        );
        obs_data_set_int(font, FONT_SIZE.as_ptr() as *const c_char, 0);
        obs_data_set_string(
            font,
            FONT_STYLE.as_ptr() as *const c_char,
            b"Regular\0".as_ptr() as *const c_char,
        );
        obs_data_set_int(font, FONT_FLAGS.as_ptr() as *const c_char, 0);
        obs_data_set_default_obj(settings, KEY_FONT_SPEC.as_ptr() as *const c_char, font);
        obs_data_release(font);
    }
    obs_data_set_default_int(settings, KEY_SUNG.as_ptr() as *const c_char, DEFAULT_SUNG);
    obs_data_set_default_int(
        settings,
        KEY_UNSUNG.as_ptr() as *const c_char,
        DEFAULT_UNSUNG,
    );
    obs_data_set_default_int(settings, KEY_IDLE.as_ptr() as *const c_char, DEFAULT_IDLE);

    obs_data_set_default_bool(settings, KEY_ACCENT.as_ptr() as *const c_char, false);
    obs_data_set_default_bool(settings, KEY_ART_BACKDROP.as_ptr() as *const c_char, true);
}

unsafe extern "C" fn source_properties(data: *mut c_void) -> *mut c_void {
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
    let _ = obs_properties_add_text(
        props,
        KEY_ART.as_ptr() as *const c_char,
        locale::label("ArtworkFile", DESC_ART),
        OBS_TEXT_DEFAULT,
    );
    let _ = obs_properties_add_bool(
        props,
        KEY_ACCENT.as_ptr() as *const c_char,
        locale::label("AccentColour", DESC_ACCENT),
    );
    let _ = obs_properties_add_bool(
        props,
        KEY_ART_BACKDROP.as_ptr() as *const c_char,
        locale::label("ArtworkBackdrop", DESC_ART_BACKDROP),
    );
    let _ = obs_properties_add_bool(
        props,
        KEY_TRANSPARENT.as_ptr() as *const c_char,
        locale::label("TransparentBackground", DESC_TRANSPARENT),
    );
    let _ = obs_properties_add_color(
        props,
        KEY_BACKGROUND.as_ptr() as *const c_char,
        locale::label("BackgroundColour", DESC_BACKGROUND),
    );
    // Style packages found under the plugin's data directory. The setting stores
    // an index, so a package renamed on disk falls back to "None" rather than
    // pointing at someone else's colours.
    let style = obs_properties_add_list(
        props,
        KEY_STYLE.as_ptr() as *const c_char,
        locale::label("Style", DESC_STYLE),
        OBS_COMBO_TYPE_LIST,
        OBS_COMBO_FORMAT_INT,
    );
    if let Ok(none) = std::ffi::CString::new(locale::string("StyleNone", "None")) {
        obs_property_list_add_int(style, none.as_ptr() as *const c_char, 0);
    }
    for (index, package) in crate::style::packages().iter().enumerate() {
        if let Ok(name) = std::ffi::CString::new(package.name.as_str()) {
            obs_property_list_add_int(style, name.as_ptr() as *const c_char, index as i64 + 1);
        }
    }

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

unsafe fn log_info(message: &str) {
    if let Ok(text) = std::ffi::CString::new(message) {
        blog(LOG_INFO, b"%s\0".as_ptr() as *const c_char, text.as_ptr());
    }
}

/// Ask the worker to forget the playing track, then resolve it again.
unsafe extern "C" fn forget_current(
    _props: *mut c_void,
    _property: *mut c_void,
    data: *mut c_void,
) -> bool {
    let _ = catch_unwind(AssertUnwindSafe(|| send_repair(data, Request::Forget)));
    true
}

/// Clear the refusals recorded for the playing track.
unsafe extern "C" fn allow_current(
    _props: *mut c_void,
    _property: *mut c_void,
    data: *mut c_void,
) -> bool {
    let _ = catch_unwind(AssertUnwindSafe(|| send_repair(data, Request::Allow)));
    true
}

fn send_repair(data: *mut c_void, request: fn(lyra_resolve::TrackKey) -> Request) {
    let locked = unsafe { lock_source(data) };
    let Some(mut guard) = locked else {
        return;
    };
    let session = &mut guard.session;
    let Some(key) = session.last_key.clone() else {
        eprintln!("lyra-obs: there is no track to repair yet");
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
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if data.is_null() {
            return;
        }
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
        source.apply_art(&read_string(settings, KEY_ART));
        source.refresh_accent();
    }));
}

unsafe extern "C" fn source_tick(data: *mut c_void, _seconds: f32) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if data.is_null() {
            return;
        }
        let Some(mut guard) = lock_source(data) else {
            return;
        };
        let source = &mut *guard;
        let out = source.session.tick();
        if out.new_track {
            // Drop the art for the previous track, then fall back to the configured file.
            let path = source.art_path.clone();
            source.art_path.clear();
            source.apply_art(&path);
        }
        if let Some(bytes) = out.artwork {
            if let Some(renderer) = &mut source.renderer {
                if !renderer.set_artwork(Some(&bytes)) {
                    eprintln!("lyra-obs: artwork did not decode ({} bytes)", bytes.len());
                }
            }
            source.refresh_accent();
        }
    }));
}

unsafe extern "C" fn source_render(data: *mut c_void, effect: *mut c_void) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if data.is_null() {
            return;
        }
        if let Some(mut guard) = lock_source(data) {
            guard.draw(effect);
        }
    }));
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
struct FontSpec {
    face: String,
    size: f32,
    bold: bool,
    italic: bool,
}

unsafe fn read_font(settings: *mut c_void, key: &[u8]) -> FontSpec {
    let mut spec = FontSpec {
        face: String::new(),
        size: 0.0,
        bold: false,
        italic: false,
    };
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
    let message = format!(
        "lyra_obs was built against OBS 30; host is {version}. The source ABI is unchanged, so this is informational."
    );
    if let Ok(text) = std::ffi::CString::new(message) {
        blog(
            crate::obs::LOG_INFO,
            b"%s\0".as_ptr() as *const c_char,
            text.as_ptr(),
        );
    }
}

#[no_mangle]
pub extern "C" fn obs_module_load() -> bool {
    unsafe {
        crate::spectrum::register();
        crate::spectrum::register_audio();
        eprintln!("lyra-obs: lyric overlay and spectrum sources registered");
        // One line at load: which language answered, and an example, so a bug
        // report carries it and a missing translation is obvious.
        let sample = locale::string("Width", "Width");
        let missing = locale::string("NoticeMissing", "no synced lyrics found");
        log_info(&format!(
            "i18n: language={} Width={sample:?} NoticeMissing={missing:?}",
            crate::locale::language()
        ));

        if let Some(dir) = lyra_resolve::cache::obs_dir() {
            // Said once at load so the path is discoverable without a playing
            // track; the resolver worker uses the same directory.
            log_info(&format!("lyrics cached under {}", dir.display()));
        }

        // A user who installed no styles should see that in the log rather than
        // wonder why the list is empty.
        let packages = crate::style::packages();
        let directory = crate::style::directory()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "none".to_string());
        log_info(&format!(
            "styles: {} package(s) under {directory}",
            packages.len()
        ));
        for package in &packages {
            log_info(&format!("style available: {}", package.name));
        }

        if std::env::var_os("LYRA_OBS_PROPS_SELFTEST").is_some() {
            // Builds the dialog without a user, so the property code and the
            // button registration are exercised by a normal load.
            let props = source_properties(std::ptr::null_mut());
            if !props.is_null() {
                obs_properties_destroy(props);
            }
            log_info("properties self-test passed");
        }
        obs_register_source_s(&INFO.0, SOURCE_INFO_SIZE);
        report_host_version();
    }
    true
}

#[no_mangle]
pub extern "C" fn obs_module_unload() {
    unsafe {
        crate::spectrum::unregister_audio();
    }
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
}
