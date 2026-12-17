//! C ABI for the lyric overlay.
//!
//! The library owns a runtime thread: it watches the system media session,
//! resolves lyrics, rasterises frames and presents them in a layered window. A
//! host creates an engine, installs a callback, and starts it.
//!
//! Rules that matter for C callers:
//!
//! - Every entry point is `catch_unwind`-protected. A panic becomes
//!   [`LYRA_E_INTERNAL`], never an unwind into the host.
//! - Strings are UTF-8, borrowed for the duration of the call only.
//! - `lyra_last_error` returns a pointer owned by the calling thread, valid until
//!   the next call on that thread.
//! - The event callback runs on the runtime thread, except for the warnings of a
//!   style package, which arrive before `lyra_set_style` returns. It may take
//!   locks, but it must not call back into this library.
//! - The engine handle is not a reference-counted object: one `lyra_create`, one
//!   `lyra_destroy`.

#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lyra_clock::MediaClock;
use lyra_model::Cursor;
use lyra_parse::Lyrics;
use lyra_render::{FontSource, Renderer};
use lyra_scene::{Builder, Theme, WritingMode};

/// Bump when the struct layouts or the function set change.
pub const ABI_VERSION: u32 = 1;

pub const LYRA_OK: i32 = 0;
pub const LYRA_E_INVALID: i32 = -1;
pub const LYRA_E_STATE: i32 = -2;
pub const LYRA_E_INTERNAL: i32 = -3;

/// Event kinds delivered to [`LyraEventFn`].
pub const LYRA_EVENT_READY: i32 = 1;
pub const LYRA_EVENT_TRACK: i32 = 2;
pub const LYRA_EVENT_LYRICS: i32 = 3;
pub const LYRA_EVENT_LINE: i32 = 4;
pub const LYRA_EVENT_CLOSED: i32 = 5;
pub const LYRA_EVENT_ERROR: i32 = 6;
pub const LYRA_EVENT_STOPPED: i32 = 7;

/// Option flags.
pub const LYRA_FLAG_FOLLOW: u32 = 1;
pub const LYRA_FLAG_RESOLVE: u32 = 2;
pub const LYRA_FLAG_WINDOW: u32 = 4;
/// Keep bilingual pairs on the timeline instead of merging them into
/// `translation`.
pub const LYRA_FLAG_KEEP_TRANSLATION_LINES: u32 = 8;
/// Create no window and keep the rendered frame available to
/// [`lyra_render_frame`].
pub const LYRA_FLAG_OFFSCREEN: u32 = 16;
/// Set eligible lyrics in vertical columns, right to left. Documents with
/// Latin letters or Hangul stay horizontal.
pub const LYRA_FLAG_VERTICAL: u32 = 32;

/// Event callback. `json` is UTF-8 and only valid for the duration of the call.
pub type LyraEventFn =
    Option<unsafe extern "C" fn(user: *mut c_void, kind: i32, json: *const c_char)>;

/// Creation options. `struct_size` must be set to `sizeof(LyraOptions)`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LyraOptions {
    pub struct_size: u32,
    pub width: u32,
    pub height: u32,
    /// Where the strip sits vertically, as a fraction of the screen height.
    pub top_fraction: f32,
    /// Bit set of `LYRA_FLAG_*`.
    pub flags: u32,
    /// Optional font file, UTF-8, `NULL` for the system default.
    pub font_path: *const c_char,
    /// Optional lyric cache directory, `NULL` for the default location.
    pub cache_dir: *const c_char,
    /// Optional local lyric library, `NULL` to skip local lookup.
    pub library_dir: *const c_char,

    // ---- appended after 0.1.0 -------------------------------------------
    // A host built against an older header stops before these; they are read
    // only when `struct_size` covers them.
    /// Optional font family, UTF-8, `NULL` for the default.
    pub font_family: *const c_char,
    /// Font size in pixels; `0` derives it from the height.
    pub font_px: f32,
    /// Sung colour as `0xRRGGBB`; `0` keeps the default.
    pub sung: u32,
    /// Unsung colour as `0xRRGGBB`; `0` keeps the default.
    pub unsung: u32,
    /// Colour of the inactive lines as `0xRRGGBB`; `0` keeps the default.
    pub idle: u32,
    /// Style bits: 1 bold, 2 italic.
    pub font_style: u32,
    /// Optional artwork file, UTF-8, `NULL` to use the session thumbnail. A file
    /// that cannot be read or decoded is reported, and the thumbnail used.
    pub art_path: *const c_char,
    /// Monitor index for the overlay window; `0` is the primary.
    pub monitor: u32,
}

#[derive(Debug, Clone)]
struct Options {
    width: u32,
    height: u32,
    top_fraction: f32,
    follow: bool,
    resolve: bool,
    window: bool,
    offscreen: bool,
    font_path: Option<String>,
    cache_dir: Option<String>,
    library_dir: Option<String>,
    font_family: Option<String>,
    font_px: f32,
    sung: Option<u32>,
    unsung: Option<u32>,
    idle: Option<u32>,
    font_bold: bool,
    font_italic: bool,
    art_path: Option<String>,
    monitor: u32,
    merge_translations: bool,
    vertical: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 300,
            top_fraction: 0.55,
            follow: true,
            resolve: true,
            window: true,
            offscreen: false,
            font_path: None,
            cache_dir: None,
            library_dir: None,
            font_family: None,
            font_px: 0.0,
            sung: None,
            unsung: None,
            idle: None,
            font_bold: false,
            font_italic: false,
            art_path: None,
            monitor: 0,
            merge_translations: true,
            vertical: false,
        }
    }
}

/// What the host chose for the picture: a style package, and the pictures for its
/// decorations.
///
/// It outlives a run of the engine, so a start after a stop looks the same, and
/// what a host uploads before the first start is not lost.
#[derive(Default)]
struct Look {
    /// Counts the changes. The style and every sprite carry the number of the
    /// change they came with, so the engine can tell what it has not drawn yet.
    version: u64,
    style: Option<(u64, Arc<lyra_style::Style>)>,
    style_path: Option<String>,
    sprites: BTreeMap<usize, (u64, Arc<[u8]>)>,
}

/// What is new in a [`Look`]. A new style comes with all its sprites, because
/// loading one empties the table.
struct LookChange {
    version: u64,
    style: Option<Arc<lyra_style::Style>>,
    sprites: Vec<(usize, Arc<[u8]>)>,
}

impl Look {
    fn since(&self, drawn: u64) -> LookChange {
        let style = self.style.as_ref().filter(|(since, _)| *since > drawn);
        let sprites = self.sprites.iter().filter(|(_, (since, _))| *since > drawn);
        LookChange {
            version: self.version,
            style: style.map(|(_, style)| Arc::clone(style)),
            sprites: sprites
                .map(|(index, (_, bytes))| (*index, Arc::clone(bytes)))
                .collect(),
        }
    }
}

/// Lock what a panic elsewhere may have left locked: nothing here is ever left
/// half changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

struct Shared {
    opts: Options,
    stop: AtomicBool,
    running: AtomicBool,
    offset_ms: AtomicI64,
    lyrics: Mutex<Option<Arc<Lyrics>>>,
    callback: Mutex<Option<(usize, LyraEventFn)>>,
    look: Mutex<Look>,
    /// [`Look::version`], so the runtime loop only locks when there is news.
    look_version: AtomicU64,
    /// The most recent frame, premultiplied BGRA, top-down.
    frame: Mutex<Option<FrameSlot>>,
}

/// One rendered frame, kept so a host can copy it without touching the scene.
///
#[derive(Clone)]
struct FrameSlot {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

// The user pointer is opaque to this crate; the contract puts the burden of
// thread-safety on whoever installs the callback.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    fn new(opts: Options) -> Self {
        Self {
            opts,
            stop: AtomicBool::new(false),
            running: AtomicBool::new(false),
            offset_ms: AtomicI64::new(0),
            lyrics: Mutex::new(None),
            callback: Mutex::new(None),
            look: Mutex::new(Look::default()),
            look_version: AtomicU64::new(0),
            frame: Mutex::new(None),
        }
    }

    /// Change the look. `change` gets the number this change has.
    fn change_look(&self, change: impl FnOnce(&mut Look, u64)) {
        let mut look = lock(&self.look);
        look.version += 1;
        let version = look.version;
        change(&mut look, version);
        self.look_version.store(version, Ordering::SeqCst);
    }

    /// Load `path` as a style package, report its warnings and publish it to the
    /// runtime loop.
    ///
    /// Parsing happens on the caller's thread: a package is a few kilobytes, and
    /// a bad one should fail to the caller rather than become a log line in the
    /// loop.
    fn load_style(&self, path: &str) -> Result<(), String> {
        let style = lyra_style::Style::from_path(path).map_err(|err| err.message)?;
        let style = Arc::new(style);
        self.change_look(|look, version| {
            look.style = Some((version, Arc::clone(&style)));
            look.style_path = Some(path.to_string());
            // They were for the decorations of the package before.
            look.sprites.clear();
        });
        for warning in &style.warnings {
            self.error(warning);
        }
        Ok(())
    }

    fn emit(&self, kind: i32, payload: serde_json::Value) {
        let Some((user, Some(callback))) = *lock(&self.callback) else {
            return;
        };
        let json = payload.to_string();
        let Ok(text) = CString::new(json) else { return };
        unsafe { callback(user as *mut c_void, kind, text.as_ptr()) };
    }

    fn error(&self, message: &str) {
        self.emit(LYRA_EVENT_ERROR, serde_json::json!({ "message": message }));
    }
}

/// Opaque engine handle.
pub struct LyraEngine {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

thread_local! {
    static LAST_ERROR: std::cell::RefCell<Option<CString>> = const { std::cell::RefCell::new(None) };
}

/// The `LYRA_EVENT_LINE` payload.
///
/// Words carry per-fragment timing so a host can draw per-character effects
/// without parsing the text again; `ruby` indexes the line's characters, and
/// `role` says which voice the line belongs to.
fn line_payload(index: usize, line: &lyra_model::Line) -> serde_json::Value {
    let words: Vec<serde_json::Value> = line
        .syllables
        .iter()
        .map(|syllable| {
            serde_json::json!({
                "text": syllable.text,
                "start_ms": syllable.start_ms,
                "end_ms": syllable.end_ms(),
            })
        })
        .collect();
    let ruby: Vec<serde_json::Value> = line
        .ruby
        .iter()
        .map(|ruby| {
            serde_json::json!({
                "start": ruby.start,
                "len": ruby.len,
                "reading": ruby.reading,
            })
        })
        .collect();
    serde_json::json!({
        "index": index,
        "start_ms": line.start_ms,
        "end_ms": line.end_ms,
        "text": line.text,
        "translation": line.translation,
        "romanization": line.romanization,
        "role": line.role.as_str(),
        "words": words,
        "ruby": ruby,
    })
}

fn set_last_error(message: &str) {
    let text = CString::new(message).unwrap_or_else(|_| CString::new("error").unwrap());
    // A thread that is ending has no slot any more, and nobody to read it.
    let _ = LAST_ERROR.try_with(|slot| *slot.borrow_mut() = Some(text));
}

/// Run the body of an entry point. A panic in it becomes `failed` and a message,
/// never an unwind into the host.
fn guarded<T>(what: &str, failed: T, body: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| {
        set_last_error(&format!("panic while {what}"));
        failed
    })
}

/// [`guarded`], for the entry points that work on an engine.
unsafe fn on_engine(
    engine: *mut LyraEngine,
    what: &str,
    body: impl FnOnce(&LyraEngine) -> i32,
) -> i32 {
    guarded(what, LYRA_E_INTERNAL, || match engine.as_ref() {
        Some(engine) => body(engine),
        None => {
            set_last_error("engine is null");
            LYRA_E_INVALID
        }
    })
}

/// A string the caller passed, or `None` after saying what is wrong with it.
unsafe fn text_argument<'a>(text: *const c_char, what: &str) -> Option<&'a str> {
    if text.is_null() {
        set_last_error(&format!("{what} is null"));
        return None;
    }
    let text = CStr::from_ptr(text).to_str();
    if text.is_err() {
        set_last_error(&format!("{what} is not UTF-8"));
    }
    text.ok()
}

// ---------------------------------------------------------------------------
// Exported surface
// ---------------------------------------------------------------------------

/// ABI version of the loaded library.
#[no_mangle]
pub extern "C" fn lyra_abi_version() -> u32 {
    ABI_VERSION
}

/// Create an engine. Returns `NULL` on failure; see [`lyra_last_error`].
///
/// # Safety
/// `options` must point to a valid `LyraOptions` for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn lyra_create(options: *const LyraOptions) -> *mut LyraEngine {
    let failed = std::ptr::null_mut();
    guarded("creating the engine", failed, || create_impl(options))
}

/// Destroy an engine, stopping the runtime thread first.
///
/// The library may be unloaded afterwards. It stays in the process when a lookup
/// is still waiting for a server then, until the process ends.
///
/// # Safety
/// `engine` must be a pointer returned by [`lyra_create`] and not used afterwards.
#[no_mangle]
pub unsafe extern "C" fn lyra_destroy(engine: *mut LyraEngine) {
    guarded("destroying the engine", (), || {
        if !engine.is_null() {
            Box::from_raw(engine).stop_runtime();
        }
    })
}

/// Start the runtime thread.
///
/// An engine that ended by itself, which [`LYRA_EVENT_STOPPED`] reports, can be
/// started again like one that was stopped.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn lyra_start(engine: *mut LyraEngine) -> i32 {
    on_engine(engine, "starting", LyraEngine::start)
}

/// Stop the runtime thread and wait for it.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn lyra_stop(engine: *mut LyraEngine) -> i32 {
    on_engine(engine, "stopping", |engine| {
        if engine.stop_runtime() {
            return LYRA_OK;
        }
        set_last_error("engine is not running");
        LYRA_E_STATE
    })
}

/// Install the event callback. Passing a null callback removes it.
///
/// # Safety
/// `engine` must be a valid handle. `user` is passed through untouched.
#[no_mangle]
pub unsafe extern "C" fn lyra_set_event_callback(
    engine: *mut LyraEngine,
    user: *mut c_void,
    callback: LyraEventFn,
) -> i32 {
    on_engine(engine, "setting the callback", |engine| {
        *lock(&engine.shared.callback) = callback.map(|f| (user as usize, Some(f)));
        LYRA_OK
    })
}

/// Replace the lyric document from text.
///
/// `format`: 0 auto-detect, 1 LRC, 2 Lyricify Syllable, 3 Lyricify Lines.
///
/// # Safety
/// `text` must be a NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn lyra_set_lyrics_text(
    engine: *mut LyraEngine,
    text: *const c_char,
    format: i32,
) -> i32 {
    on_engine(engine, "setting lyrics", |engine| {
        let Some(text) = text_argument(text, "lyrics text") else {
            return LYRA_E_INVALID;
        };
        let options = lyra_parse::ParseOptions {
            merge_translations: engine.shared.opts.merge_translations,
        };
        let format = match format {
            1 => lyra_parse::Format::Lrc,
            2 => lyra_parse::Format::LyricifySyllable,
            3 => lyra_parse::Format::LyricifyLines,
            _ => lyra_parse::detect(text),
        };
        match lyra_parse::parse_with_options(text, format, options) {
            Ok(lyrics) => {
                *lock(&engine.shared.lyrics) = Some(Arc::new(lyrics));
                LYRA_OK
            }
            Err(err) => {
                set_last_error(&err.to_string());
                LYRA_E_INVALID
            }
        }
    })
}

/// Manual offset, the equivalent of `[offset:]`, in milliseconds.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn lyra_set_offset_ms(engine: *mut LyraEngine, offset_ms: i64) -> i32 {
    on_engine(engine, "setting the offset", |engine| {
        engine.shared.offset_ms.store(offset_ms, Ordering::SeqCst);
        LYRA_OK
    })
}

/// True while the runtime thread is alive.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn lyra_is_running(engine: *mut LyraEngine) -> i32 {
    guarded("reading the state", 0, || match engine.as_ref() {
        Some(engine) => engine.shared.running.load(Ordering::SeqCst).into(),
        None => 0,
    })
}

/// Load a style package from its folder or its `style.json`.
///
/// Returns `LYRA_OK`, or `LYRA_E_INVALID` with the reason in `lyra_last_error`.
/// The package is parsed on the calling thread, which also gets its warnings as
/// [`LYRA_EVENT_ERROR`] events. The runtime thread picks the package up on its
/// next frame, or when the engine starts.
///
/// # Safety
/// `engine` must be a handle from `lyra_create`, and `path` must be a
/// NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn lyra_set_style(engine: *mut LyraEngine, path: *const c_char) -> i32 {
    on_engine(engine, "setting the style", |engine| {
        match text_argument(path, "style path") {
            Some(path) => engine.load_style(path),
            None => LYRA_E_INVALID,
        }
    })
}

/// Re-read the package last passed to `lyra_set_style`.
///
/// # Safety
/// `engine` must be a handle from `lyra_create`.
#[no_mangle]
pub unsafe extern "C" fn lyra_reload_style(engine: *mut LyraEngine) -> i32 {
    on_engine(engine, "reloading the style", |engine| {
        let path = lock(&engine.shared.look).style_path.clone();
        match path {
            Some(path) => engine.load_style(&path),
            None => {
                set_last_error("no style package is loaded");
                LYRA_E_STATE
            }
        }
    })
}

/// Describe the loaded package as JSON: `{"name":"..","loaded":true}`.
///
/// # Safety
/// `engine` must be a handle from `lyra_create`; `buffer` must have room for
/// `capacity` bytes.
#[no_mangle]
pub unsafe extern "C" fn lyra_style_json(
    engine: *mut LyraEngine,
    buffer: *mut c_char,
    capacity: u32,
) -> i32 {
    on_engine(engine, "describing the style", |engine| {
        if buffer.is_null() || capacity == 0 {
            set_last_error("style buffer is null or empty");
            return LYRA_E_INVALID;
        }
        let loaded = lock(&engine.shared.look).style.clone();
        let name = loaded.as_ref().map_or("", |(_, style)| &style.name);
        let text = serde_json::json!({ "name": name, "loaded": loaded.is_some() }).to_string();
        let bytes = text.as_bytes();
        if bytes.len() + 1 > capacity as usize {
            set_last_error("style buffer is too small");
            return LYRA_E_INVALID;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer as *mut u8, bytes.len());
        *buffer.add(bytes.len()) = 0;
        LYRA_OK
    })
}

/// Upload a sprite for a style package's decoration.
///
/// `index` is the decoration's position in the package's `decorations` array,
/// not counting the ones loading dropped with a warning, such as a picture named
/// by a path outside the package folder. It works before the engine starts and
/// lasts over a stop. The bytes are decoded on the runtime thread. Loading a style
/// clears the table, so a host that reloads a package uploads its sprites again.
///
/// # Safety
/// `engine` must be a handle from `lyra_create`; `bytes` must point at `len`
/// readable bytes.
#[no_mangle]
pub unsafe extern "C" fn lyra_set_sprite(
    engine: *mut LyraEngine,
    index: u32,
    bytes: *const u8,
    len: u32,
) -> i32 {
    on_engine(engine, "setting a sprite", |engine| {
        if bytes.is_null() || len == 0 {
            set_last_error("sprite bytes are null or empty");
            return LYRA_E_INVALID;
        }
        let data: Arc<[u8]> = std::slice::from_raw_parts(bytes, len as usize).into();
        engine.shared.change_look(|look, version| {
            look.sprites.insert(index as usize, (version, data));
        });
        LYRA_OK
    })
}

/// Copy the most recent rendered frame into caller memory.
///
/// The frame is premultiplied BGRA, top-down, `width * 4` bytes per row before
/// `stride`. `width` and `height` must match the engine's, because the scene is
/// laid out for one size. The engine renders on its own tick, so a caller at 60 Hz
/// sees frames at most one tick old. `time_ms` is reserved for a caller that wants
/// a certain moment: pass `-1`, it has no effect.
///
/// # Safety
/// `engine` must be a handle from `lyra_create`; `bgra` must have room for
/// `stride * height` bytes.
#[no_mangle]
pub unsafe extern "C" fn lyra_render_frame(
    engine: *mut LyraEngine,
    width: u32,
    height: u32,
    _time_ms: i64,
    bgra: *mut u8,
    stride: u32,
) -> i32 {
    on_engine(engine, "copying a frame", |engine| {
        if bgra.is_null() {
            set_last_error("frame buffer is null");
            return LYRA_E_INVALID;
        }
        let opts = &engine.shared.opts;
        if width != opts.width || height != opts.height {
            set_last_error(&format!(
                "the engine renders {}x{}, not {width}x{height}",
                opts.width, opts.height
            ));
            return LYRA_E_INVALID;
        }
        if stride < width * 4 {
            set_last_error("stride is smaller than one row of pixels");
            return LYRA_E_INVALID;
        }
        if !opts.offscreen {
            set_last_error("the engine was created without LYRA_FLAG_OFFSCREEN");
            return LYRA_E_STATE;
        }
        let frame = lock(&engine.shared.frame).clone();
        let Some(frame) = frame else {
            set_last_error("no frame has been rendered yet");
            return LYRA_E_STATE;
        };
        let row = frame.width as usize * 4;
        for y in 0..frame.height as usize {
            let src = &frame.pixels[y * row..(y + 1) * row];
            let dst = bgra.add(y * stride as usize);
            std::ptr::copy_nonoverlapping(src.as_ptr(), dst, row);
        }
        LYRA_OK
    })
}

/// Last error on the calling thread, or `NULL`.
#[no_mangle]
pub extern "C" fn lyra_last_error() -> *const c_char {
    let none = std::ptr::null();
    guarded("reading the last error", none, || {
        let text = |slot: &std::cell::RefCell<Option<CString>>| {
            slot.borrow().as_ref().map_or(none, |text| text.as_ptr())
        };
        LAST_ERROR.try_with(text).unwrap_or(none)
    })
}

// ---------------------------------------------------------------------------
// Implementation
// ---------------------------------------------------------------------------

/// Byte offsets of the appended option fields.
///
/// The struct is read field by field so a host built against an older header
/// keeps working: anything past `struct_size` is left at its default.
#[derive(Debug, Clone, Copy)]
struct AppendedOffsets {
    font_family: usize,
    font_px: usize,
    sung: usize,
    unsung: usize,
    idle: usize,
    font_style: usize,
    art_path: usize,
    monitor: usize,
    /// Size of the fields every host must provide.
    required: usize,
}

fn appended_offsets() -> AppendedOffsets {
    let probe = LyraOptions {
        struct_size: 0,
        width: 0,
        height: 0,
        top_fraction: 0.0,
        flags: 0,
        font_path: std::ptr::null(),
        cache_dir: std::ptr::null(),
        library_dir: std::ptr::null(),
        font_family: std::ptr::null(),
        font_px: 0.0,
        sung: 0,
        unsung: 0,
        idle: 0,
        font_style: 0,
        art_path: std::ptr::null(),
        monitor: 0,
    };
    let base = &probe as *const LyraOptions as usize;
    let offset = |field: usize| field - base;
    let font_family = offset(&probe.font_family as *const _ as usize);
    AppendedOffsets {
        font_family,
        font_px: offset(&probe.font_px as *const _ as usize),
        sung: offset(&probe.sung as *const _ as usize),
        unsung: offset(&probe.unsung as *const _ as usize),
        idle: offset(&probe.idle as *const _ as usize),
        font_style: offset(&probe.font_style as *const _ as usize),
        art_path: offset(&probe.art_path as *const _ as usize),
        monitor: offset(&probe.monitor as *const _ as usize),
        required: font_family,
    }
}

/// Copy an appended field out of the caller's struct when it is there.
unsafe fn read_appended<T: Copy>(
    options: *const LyraOptions,
    offset: usize,
    size: u32,
    fallback: T,
) -> T {
    if (size as usize) < offset + std::mem::size_of::<T>() {
        return fallback;
    }
    std::ptr::read_unaligned((options as *const u8).add(offset) as *const T)
}

unsafe fn create_impl(options: *const LyraOptions) -> *mut LyraEngine {
    if options.is_null() {
        set_last_error("options is null");
        return std::ptr::null_mut();
    }
    // Only single fields are read. The caller's struct may be a shorter one, and a
    // reference would claim all of this one.
    let offsets = appended_offsets();
    let size = (*options).struct_size;
    if (size as usize) < offsets.required {
        set_last_error(&format!(
            "struct_size {size} is smaller than the {} bytes this build needs",
            offsets.required
        ));
        return std::ptr::null_mut();
    }

    let (flags, top_fraction) = ((*options).flags, (*options).top_fraction);
    let opts = Options {
        width: (*options).width.clamp(64, 8192),
        height: (*options).height.clamp(64, 8192),
        top_fraction: if top_fraction > 0.0 && top_fraction < 1.0 {
            top_fraction
        } else {
            0.55
        },
        follow: flags & LYRA_FLAG_FOLLOW != 0,
        resolve: flags & LYRA_FLAG_RESOLVE != 0,
        window: flags & LYRA_FLAG_WINDOW != 0,
        offscreen: flags & LYRA_FLAG_OFFSCREEN != 0 || flags & LYRA_FLAG_WINDOW == 0,
        merge_translations: flags & LYRA_FLAG_KEEP_TRANSLATION_LINES == 0,
        vertical: flags & LYRA_FLAG_VERTICAL != 0,
        font_path: read_string((*options).font_path),
        cache_dir: read_string((*options).cache_dir),
        library_dir: read_string((*options).library_dir),
        font_family: read_string(read_appended(
            options,
            offsets.font_family,
            size,
            std::ptr::null(),
        )),
        font_px: read_appended(options, offsets.font_px, size, 0.0f32),
        sung: read_color(read_appended(options, offsets.sung, size, 0u32)),
        unsung: read_color(read_appended(options, offsets.unsung, size, 0u32)),
        idle: read_color(read_appended(options, offsets.idle, size, 0u32)),
        font_bold: read_appended(options, offsets.font_style, size, 0u32) & 1 != 0,
        font_italic: read_appended(options, offsets.font_style, size, 0u32) & 2 != 0,
        art_path: read_string(read_appended(
            options,
            offsets.art_path,
            size,
            std::ptr::null(),
        )),
        monitor: read_appended(options, offsets.monitor, size, 0u32),
    };

    let engine = Box::new(LyraEngine {
        shared: Arc::new(Shared::new(opts)),
        thread: Mutex::new(None),
    });
    Box::into_raw(engine)
}

/// `0xRRGGBB`, with zero meaning "keep the default".
fn color_from_rgb(value: u32) -> lyra_scene::Color {
    lyra_scene::Color::rgb(
        ((value >> 16) & 0xFF) as f32 / 255.0,
        ((value >> 8) & 0xFF) as f32 / 255.0,
        (value & 0xFF) as f32 / 255.0,
    )
}

fn read_color(value: u32) -> Option<u32> {
    if value == 0 {
        None
    } else {
        Some(value & 0x00FF_FFFF)
    }
}

unsafe fn read_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok().map(|s| s.to_string())
}

impl LyraEngine {
    fn start(&self) -> i32 {
        let mut slot = lock(&self.thread);
        if let Some(thread) = slot.take() {
            // From its own callback, the thread would wait for itself.
            let own_thread = thread.thread().id() == std::thread::current().id();
            if self.shared.running.load(Ordering::SeqCst) || own_thread {
                *slot = Some(thread);
                set_last_error("engine is already running");
                return LYRA_E_STATE;
            }
            // The last run ended by itself, so nobody has waited for its thread.
            let _ = thread.join();
        }

        self.shared.stop.store(false, Ordering::SeqCst);
        self.shared.running.store(true, Ordering::SeqCst);
        let shared = Arc::clone(&self.shared);
        match std::thread::Builder::new()
            .name("lyra-engine".into())
            .spawn(move || runtime(&shared, run))
        {
            Ok(handle) => {
                *slot = Some(handle);
                LYRA_OK
            }
            Err(err) => {
                self.shared.running.store(false, Ordering::SeqCst);
                set_last_error(&format!("cannot start runtime thread: {err}"));
                LYRA_E_INTERNAL
            }
        }
    }

    /// Stop the runtime thread and wait for it. Returns whether there was one.
    fn stop_runtime(&self) -> bool {
        let mut slot = lock(&self.thread);
        let Some(thread) = slot.take() else {
            return false;
        };
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = thread.join();
        true
    }

    fn load_style(&self, path: &str) -> i32 {
        match self.shared.load_style(path) {
            Ok(()) => LYRA_OK,
            Err(message) => {
                set_last_error(&message);
                LYRA_E_INVALID
            }
        }
    }
}

/// The runtime thread. Whatever ends it, the host hears of it and can start again.
fn runtime(shared: &Shared, run: impl FnOnce(&Shared) -> Result<(), String>) {
    let ended = catch_unwind(AssertUnwindSafe(|| run(shared))).unwrap_or_else(|panic| {
        let text = panic.downcast_ref::<String>().map(String::as_str);
        let text = text.or_else(|| panic.downcast_ref::<&str>().copied());
        let text = text.unwrap_or("no message");
        Err(format!("panic in the runtime thread: {text}"))
    });
    if let Err(message) = ended {
        shared.error(&message);
    }
    shared.running.store(false, Ordering::SeqCst);
    shared.emit(LYRA_EVENT_STOPPED, serde_json::json!({}));
}

/// What the overlay should say while it has nothing to show.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Lookup {
    #[default]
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

/// A finished lookup, and the track it was for.
type LookupResult = (lyra_resolve::TrackKey, Option<lyra_resolve::Resolved>);

/// The song the engine follows, and how far the search for its words is.
#[derive(Default)]
struct Following {
    key: Option<lyra_resolve::TrackKey>,
    lookup: Lookup,
    /// The words a lookup put on screen. Words the host set itself are not a
    /// lookup's to take away.
    looked_up: Option<Arc<Lyrics>>,
}

impl Following {
    /// The player published its track. Returns the one to look up, if it is news.
    ///
    /// Players publish the album or the length of a song late. That starts another
    /// lookup, which knows more, but what is on screen stays until it has ended.
    fn on_session(
        &mut self,
        shared: &Shared,
        info: lyra_smtc::MediaInfo,
    ) -> Option<lyra_resolve::TrackKey> {
        let track = serde_json::json!({
            "title": info.title,
            "artist": info.artist,
            "album": info.album,
            "duration_ms": info.duration_ms,
            "app": info.app,
        });
        let key = lyra_resolve::TrackKey {
            title: info.title,
            artist: info.artist,
            album: info.album,
            duration_ms: info.duration_ms,
        };
        let same_song = self.is_song(&key);
        if !same_song {
            // Nothing from the previous song survives the switch, so a host never
            // shows the wrong words while the new track is being looked up. They go
            // before the event: a host may answer it with words of its own.
            self.looked_up = None;
            *lock(&shared.lyrics) = None;
        }
        shared.emit(LYRA_EVENT_TRACK, track);
        if self.key.as_ref() == Some(&key) {
            return None;
        }
        if !same_song {
            shared.emit(
                LYRA_EVENT_LYRICS,
                serde_json::json!({ "source": "", "lines": 0, "detail": "new track" }),
            );
        }
        self.key = Some(key.clone());
        self.lookup = if key.is_usable() {
            Lookup::Looking
        } else {
            Lookup::Idle
        };
        key.is_usable().then_some(key)
    }

    /// Whether the song that plays is this one.
    fn is_song(&self, key: &lyra_resolve::TrackKey) -> bool {
        self.key
            .as_ref()
            .map_or(false, |playing| playing.same_song(key))
    }

    /// The player is gone, and its song with it.
    fn on_closed(&mut self, shared: &Shared) {
        *self = Self::default();
        *lock(&shared.lyrics) = None;
        shared.emit(LYRA_EVENT_CLOSED, serde_json::json!({}));
    }

    /// Use a finished lookup, unless the player has moved on since.
    ///
    /// When a second lookup for the same song finds nothing, the first one's words
    /// were for another recording.
    fn take_result(&mut self, shared: &Shared, (key, found): LookupResult) {
        if !key.still_answers(self.key.as_ref(), found.is_some()) {
            return;
        }
        match found {
            Some(found) => {
                shared.emit(
                    LYRA_EVENT_LYRICS,
                    serde_json::json!({
                        "source": found.source.as_str(),
                        "lines": found.lyrics.len(),
                        "detail": found.detail,
                    }),
                );
                let lyrics = Arc::new(found.lyrics);
                self.looked_up = Some(Arc::clone(&lyrics));
                *lock(&shared.lyrics) = Some(lyrics);
                self.lookup = Lookup::Found;
            }
            None => {
                shared.emit(
                    LYRA_EVENT_LYRICS,
                    serde_json::json!({ "source": null, "lines": 0 }),
                );
                let mut shown = lock(&shared.lyrics);
                if matches!((&*shown, &self.looked_up), (Some(a), Some(b)) if Arc::ptr_eq(a, b)) {
                    *shown = None;
                }
                self.lookup = Lookup::Missing;
            }
        }
    }
}

/// The thread that looks songs up. Dropping this ends it.
struct Lookups {
    /// Taken away to tell the thread that there is nothing more to come.
    requests: Option<Sender<lyra_resolve::TrackKey>>,
    results: Receiver<LookupResult>,
    thread: Option<JoinHandle<()>>,
}

impl Lookups {
    fn start(
        resolve: impl Fn(&lyra_resolve::TrackKey) -> Option<lyra_resolve::Resolved> + Send + 'static,
    ) -> Result<Self, String> {
        let (requests, request_rx) = mpsc::channel::<lyra_resolve::TrackKey>();
        let (result_tx, results) = mpsc::channel::<LookupResult>();
        let thread = std::thread::Builder::new()
            .name("lyra-resolve".into())
            .spawn(move || {
                while let Ok(mut key) = request_rx.recv() {
                    // Skipping through a playlist queues a request per song, and
                    // only the last one is still wanted.
                    while let Ok(newer) = request_rx.try_recv() {
                        key = newer;
                    }
                    // A document that breaks the lookup must not be the end of all
                    // others.
                    let found = guarded("looking up lyrics", None, || resolve(&key));
                    if result_tx.send((key, found)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            requests: Some(requests),
            results,
            thread: Some(thread),
        })
    }

    fn request(&self, key: lyra_resolve::TrackKey) {
        if let Some(requests) = &self.requests {
            let _ = requests.send(key);
        }
    }
}

/// How long a stop waits for a lookup that is under way.
const LOOKUP_PATIENCE: Duration = Duration::from_millis(200);

impl Drop for Lookups {
    /// A request to a server cannot be taken back and may last for many seconds,
    /// which is too long to hold up a host that stops the engine. The thread is
    /// left to itself then, but it runs code of this library, so the library has
    /// to stay where it is even when the host unloads it.
    fn drop(&mut self) {
        self.requests = None;
        let Some(thread) = self.thread.take() else {
            return;
        };
        let deadline = Instant::now() + LOOKUP_PATIENCE;
        while !thread.is_finished() {
            if Instant::now() >= deadline {
                stay_loaded();
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = thread.join();
    }
}

/// Keep this library in the process until it ends. Returns whether that worked.
#[cfg(windows)]
fn stay_loaded() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
    };

    let mut module = HMODULE::default();
    let here = PCWSTR(stay_loaded as *const u16);
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN;
    unsafe { GetModuleHandleExW(flags, here, &mut module) }.is_ok()
}

#[cfg(not(windows))]
fn stay_loaded() -> bool {
    false
}

/// The player's cover, as the picture behind the words.
#[derive(Default)]
struct Cover {
    /// One that the renderer does not have yet.
    fresh: Option<Vec<u8>>,
    /// When the cover of the song before goes, should no new one come.
    expires: Option<Instant>,
}

impl Cover {
    /// Another song plays, or none.
    fn outdated(&mut self, now: Instant) {
        // A picture that came earlier belongs to the song before.
        self.fresh = None;
        self.expires = Some(now + lyra_smtc::COVER_WAIT);
    }

    /// Hand the renderer what changed. Returns whether all of it could be drawn.
    fn update(&mut self, renderer: &mut Renderer, now: Instant) -> bool {
        let expired = self.expires.map_or(false, |at| now >= at);
        if self.fresh.is_none() && !expired {
            return true;
        }
        self.expires = None;
        let fresh = self.fresh.take();
        renderer.set_artwork(fresh.as_deref()) || fresh.is_none()
    }
}

/// Draw the host's own picture behind the words. Returns whether there is one to
/// draw, which the player's covers do not replace then.
fn show_own_artwork(shared: &Shared, renderer: &mut Renderer) -> bool {
    let Some(path) = &shared.opts.art_path else {
        return false;
    };
    let problem = match std::fs::read(path) {
        Ok(bytes) if renderer.set_artwork(Some(&bytes)) => return true,
        Ok(_) => format!("cannot decode artwork {path}"),
        Err(err) => format!("cannot read artwork {path}: {err}"),
    };
    shared.error(&problem);
    false
}

/// The font to draw with: the one the options name, else the one of the package,
/// else the system's.
///
/// The host knows this machine, so a font of its own that is missing is an error.
/// A package was made on another one. What it names and this machine lacks comes
/// back as the second value, and the system font stands in.
fn font_source(
    opts: &Options,
    style: Option<&lyra_style::Style>,
) -> Result<(FontSource, Option<String>), String> {
    let text = style.map(|style| &style.text);
    let bold = opts.font_bold || text.map_or(false, |text| text.bold);
    let italic = opts.font_italic || text.map_or(false, |text| text.italic);
    let missing = |family: &str| format!("no font family {family:?} on this machine");
    let mut lacking = None;
    let source = if let Some(path) = &opts.font_path {
        // The file is what it is, whatever the package would like.
        FontSource {
            bold: opts.font_bold,
            italic: opts.font_italic,
            ..FontSource::new(path.clone())
        }
    } else if let Some(family) = &opts.font_family {
        FontSource::styled(family, bold, italic).ok_or_else(|| missing(family))?
    } else {
        let family = text.and_then(|text| text.family.as_deref());
        let named = family.and_then(|family| FontSource::styled(family, bold, italic));
        if named.is_none() {
            lacking = family.map(missing);
        }
        named
            .or_else(|| FontSource::system_styled(bold, italic))
            .ok_or("no system font found")?
    };
    let fallback = text.and_then(|text| text.fallback_family.as_deref());
    Ok((source.with_fallback(fallback), lacking))
}

/// The look the options ask for.
fn option_theme(opts: &Options) -> Theme {
    let font_px = if opts.font_px > 0.0 {
        opts.font_px.clamp(8.0, 400.0)
    } else {
        (opts.height as f32 * 0.11).clamp(20.0, 120.0)
    };
    let mut theme = Theme {
        backdrop: None,
        ..Theme::sized(font_px)
    };
    if opts.vertical {
        theme.writing_mode = WritingMode::Vertical;
    }
    if let Some(rgb) = opts.sung {
        theme.sung = color_from_rgb(rgb);
    }
    if let Some(rgb) = opts.unsung {
        theme.unsung = color_from_rgb(rgb);
    }
    if let Some(rgb) = opts.idle {
        theme.idle = color_from_rgb(rgb).with_alpha(theme.idle.a);
    }
    theme
}

/// A package on top of the options' look. What an option names explicitly is the
/// host's last word, and the package wins over the rest.
fn styled_theme(opts: &Options, base: &Theme, style: &lyra_style::Style) -> Theme {
    let mut theme = style.to_theme(base.font_px);
    if opts.vertical {
        theme.writing_mode = WritingMode::Vertical;
    }
    if opts.font_px > 0.0 {
        theme.resize_text(base.font_px);
    }
    if opts.sung.is_some() {
        theme.sung = base.sung;
        // A gradient is drawn instead of the sung colour.
        theme.gradient = None;
    }
    if opts.unsung.is_some() {
        theme.unsung = base.unsung;
    }
    if opts.idle.is_some() {
        theme.idle = base.idle;
    }
    theme
}

/// Follow the media session, when the options ask for it, and draw.
fn run(shared: &Shared) -> Result<(), String> {
    if !shared.opts.follow {
        return drive(shared, None);
    }
    /// Ends with the function below, in whatever way that ends.
    struct Player(lyra_smtc::Watcher);
    impl Drop for Player {
        fn drop(&mut self) {
            // A player that hangs holds the thread up, and the thread runs code of
            // this library.
            if !self.0.stop() {
                stay_loaded();
            }
        }
    }
    let (watcher, events) = lyra_smtc::Watcher::start().map_err(|e| e.to_string())?;
    let _player = Player(watcher);
    drive(shared, Some(events))
}

/// Draw until the host stops the engine or closes its window. `events` come from
/// the media session to follow, if there is one.
fn drive(shared: &Shared, events: Option<Receiver<lyra_smtc::Event>>) -> Result<(), String> {
    let opts = &shared.opts;
    let clock = MediaClock::new();
    if events.is_none() {
        clock.seek_to(0);
        clock.set_paused(false);
    }

    let lookups = if opts.resolve {
        let mut resolver = lyra_resolve::Resolver::new().with_network();
        if let Some(dir) = &opts.cache_dir {
            resolver = resolver.with_cache_dir(dir);
        }
        if let Some(dir) = &opts.library_dir {
            resolver = resolver.with_local_dir(dir);
        }
        Some(Lookups::start(move |key| {
            resolver.resolve(key).ok().flatten()
        })?)
    } else {
        None
    };

    // A renderer exists in every mode: the window is one consumer of its
    // canvas, `lyra_render_frame` is the other.
    let style = lock(&shared.look).style.clone();
    let (mut font, _) = font_source(opts, style.as_ref().map(|(_, style)| &**style))?;
    let mut renderer = Renderer::new(opts.width, opts.height, &font)?;
    let own_artwork = show_own_artwork(shared, &mut renderer);
    let mut cover = Cover::default();
    let mut overlay = if opts.window {
        Some(lyra_render::window::Overlay::on_monitor(
            opts.width,
            opts.height,
            opts.top_fraction,
            opts.monitor,
        )?)
    } else {
        None
    };

    let base_theme = option_theme(opts);
    let mut theme = base_theme.clone();
    let mut drawn_look = 0u64;

    shared.emit(
        LYRA_EVENT_READY,
        serde_json::json!({ "width": opts.width, "height": opts.height, "window": opts.window }),
    );

    let mut cursor = Cursor::new();
    let mut current: Option<Arc<Lyrics>> = None;
    let mut last_line: Option<usize> = None;
    let mut following = Following::default();
    let mut applied_offset = i64::MIN;

    while !shared.stop.load(Ordering::SeqCst) {
        while let Some(Ok(event)) = events.as_ref().map(Receiver::try_recv) {
            match event {
                lyra_smtc::Event::Session(info) => {
                    let before = following.key.clone();
                    let wanted = following.on_session(shared, info);
                    if !before.map_or(false, |before| following.is_song(&before)) {
                        cover.outdated(Instant::now());
                    }
                    if let (Some(lookups), Some(key)) = (&lookups, wanted) {
                        lookups.request(key);
                    }
                }
                lyra_smtc::Event::Position {
                    position_ms,
                    updated_filetime,
                    playing,
                    rate,
                } => {
                    let age_us =
                        lyra_smtc::age_us_from(updated_filetime, lyra_smtc::filetime_now());
                    clock.observe_age(position_ms, age_us, playing, rate);
                }
                lyra_smtc::Event::Artwork { bytes, .. } => cover.fresh = Some(bytes),
                lyra_smtc::Event::Closed => {
                    following.on_closed(shared);
                    cover.outdated(Instant::now());
                }
                lyra_smtc::Event::Error(message) => shared.error(&message),
            }
        }

        if let Some(lookups) = &lookups {
            while let Ok(result) = lookups.results.try_recv() {
                following.take_result(shared, result);
            }
        }

        let snapshot = lock(&shared.lyrics).clone();
        let changed = match (&current, &snapshot) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        if changed {
            current = snapshot;
            cursor = Cursor::new();
            last_line = None;
        }

        let offset = shared.offset_ms.load(Ordering::SeqCst);
        if offset != applied_offset {
            clock.set_user_offset_ms(offset);
            applied_offset = offset;
        }

        let now = clock.position_ms();
        let index = current
            .as_ref()
            .and_then(|lyrics| cursor.active(&lyrics.lines, now));

        if index != last_line {
            last_line = index;
            if let (Some(lyrics), Some(index)) = (current.as_ref(), index) {
                shared.emit(LYRA_EVENT_LINE, line_payload(index, &lyrics.lines[index]));
            }
        }

        if let Some(window) = &mut overlay {
            if !window.pump() {
                break;
            }
        }

        if shared.look_version.load(Ordering::SeqCst) != drawn_look {
            let change = lock(&shared.look).since(drawn_look);
            drawn_look = change.version;
            // The style first: it empties the sprite table, and what is in the
            // change was uploaded after it.
            if let Some(style) = change.style {
                theme = styled_theme(opts, &base_theme, &style);
                renderer.clear_sprites();
                match font_source(opts, Some(&style)) {
                    Ok((source, lacking)) => {
                        if let Some(message) = lacking {
                            shared.error(&message);
                        }
                        if source != font {
                            match renderer.set_font(&source) {
                                Ok(()) => font = source,
                                Err(message) => shared.error(&message),
                            }
                        }
                    }
                    Err(message) => shared.error(&message),
                }
            }
            for (index, bytes) in change.sprites {
                if !renderer.set_sprite(index, &bytes) {
                    shared.error(&format!("sprite {index} did not decode"));
                }
            }
        }
        if !own_artwork && !cover.update(&mut renderer, Instant::now()) {
            shared.error("artwork did not decode");
        }

        let scene = {
            // Bind the fallback first: unwrap_or_else with a static-lifetime
            // function would otherwise force the borrow to be static too.
            let empty = empty_lyrics();
            let document = current.as_deref().unwrap_or(empty);
            let metrics = renderer.metrics();
            let notice = if current.is_some() {
                None
            } else {
                following.lookup.notice()
            };
            let builder = Builder::new(document, &theme, &metrics, opts.width, opts.height)
                .with_notice(notice);
            builder.build(now, &mut cursor)
        };
        renderer.render(&scene);
        if opts.offscreen {
            let pixels = renderer.canvas().pixels.clone();
            *lock(&shared.frame) = Some(FrameSlot {
                width: opts.width,
                height: opts.height,
                pixels,
            });
        }
        if let Some(window) = &mut overlay {
            window.update(&renderer.canvas().pixels)?;
        }

        std::thread::sleep(Duration::from_millis(16));
    }
    Ok(())
}

// Empty document used when nothing has been resolved yet.
fn empty_lyrics() -> &'static Lyrics {
    static EMPTY: std::sync::OnceLock<Lyrics> = std::sync::OnceLock::new();
    EMPTY.get_or_init(Lyrics::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn options() -> LyraOptions {
        LyraOptions {
            struct_size: std::mem::size_of::<LyraOptions>() as u32,
            width: 640,
            height: 200,
            top_fraction: 0.5,
            // Headless: tests must not create windows.
            flags: LYRA_FLAG_RESOLVE,
            font_path: std::ptr::null(),
            cache_dir: std::ptr::null(),
            library_dir: std::ptr::null(),
            font_family: std::ptr::null(),
            font_px: 0.0,
            sung: 0,
            unsung: 0,
            idle: 0,
            font_style: 0,
            art_path: std::ptr::null(),
            monitor: 0,
        }
    }

    /// A package folder for one test, taken away again at the end.
    struct Package(std::path::PathBuf);

    impl Package {
        fn new(label: &str, json: &str) -> Self {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/style-tests")
                .join(format!("{label}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("style.json"), json).unwrap();
            Self(dir)
        }

        fn path(&self) -> CString {
            CString::new(self.0.join("style.json").to_str().unwrap()).unwrap()
        }
    }

    impl Drop for Package {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const WIDTH: u32 = 320;
    const HEIGHT: u32 = 120;

    /// No window, no session and no lookup. The only text is the notice then, and
    /// one look gives the same picture on every tick.
    fn offscreen() -> LyraOptions {
        LyraOptions {
            width: WIDTH,
            height: HEIGHT,
            flags: LYRA_FLAG_OFFSCREEN,
            ..options()
        }
    }

    fn frame(engine: *mut LyraEngine) -> Option<Vec<u8>> {
        let mut pixels = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
        let out = pixels.as_mut_ptr();
        let code = unsafe { lyra_render_frame(engine, WIDTH, HEIGHT, -1, out, WIDTH * 4) };
        (code == LYRA_OK).then_some(pixels)
    }

    fn within_two_seconds(mut done: impl FnMut() -> bool) -> bool {
        (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            done()
        })
    }

    /// A cold CI runner can take several seconds to load the executable and
    /// fonts for the first frame. Give the first visible frame room for that
    /// startup work while keeping genuine failures bounded.
    const FRAME_PATIENCE: std::time::Duration = std::time::Duration::from_secs(20);

    fn wait_for_frame(mut done: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + FRAME_PATIENCE;
        loop {
            if done() {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Whether the engine draws a frame that passes `wanted`.
    fn draws(engine: *mut LyraEngine, wanted: impl Fn(&[u8]) -> bool) -> bool {
        let shown = wait_for_frame(|| frame(engine).map_or(false, |pixels| wanted(&pixels)));
        if !shown {
            let running = unsafe { lyra_is_running(engine) };
            let ready = unsafe {
                (&(*engine).shared)
                    .frame
                    .lock()
                    .map(|slot| slot.is_some())
                    .unwrap_or(false)
            };
            eprintln!("no matching frame within {FRAME_PATIENCE:?}: running={running}, frame_ready={ready}");
        }
        shown
    }

    fn last_error() -> String {
        let text = lyra_last_error();
        assert!(!text.is_null());
        unsafe { CStr::from_ptr(text) }
            .to_str()
            .unwrap()
            .to_string()
    }

    type Events = Mutex<Vec<(i32, String)>>;

    unsafe extern "C" fn collect(user: *mut c_void, kind: i32, json: *const c_char) {
        let events = &*(user as *const Events);
        let json = CStr::from_ptr(json).to_string_lossy().into_owned();
        events.lock().unwrap().push((kind, json));
    }

    #[test]
    fn a_sprite_is_drawn_whenever_it_was_uploaded() {
        let package = Package::new(
            "sprite",
            r#"{"version":1,"decorations":[
                {"image":"a.png","anchor":"frame.top-left","size_px":[16,16]}]}"#,
        );
        let path = package.path();
        let engine = unsafe { lyra_create(&offscreen()) };
        let upload = |rgba: [u8; 4]| {
            let png = lyra_render::png::encode(8, 8, &rgba.repeat(64));
            let code = unsafe { lyra_set_sprite(engine, 0, png.as_ptr(), png.len() as u32) };
            assert_eq!(code, LYRA_OK);
        };
        // The middle of the sprite, which is drawn over an empty frame.
        let shows = |bgra: [u8; 4]| {
            let at = ((8 * WIDTH + 8) * 4) as usize;
            draws(engine, |pixels| pixels[at..at + 4] == bgra)
        };
        let (red, blue, nothing) = ([0, 0, 255, 255], [255, 0, 0, 255], [0; 4]);

        assert_eq!(unsafe { lyra_set_style(engine, path.as_ptr()) }, LYRA_OK);
        upload([255, 0, 0, 255]);
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);
        assert!(shows(red), "uploaded before the start");

        // Right behind a style, so the engine sees both at once.
        assert_eq!(unsafe { lyra_set_style(engine, path.as_ptr()) }, LYRA_OK);
        upload([0, 0, 255, 255]);
        assert!(shows(blue), "uploaded right after a style");

        // Loading takes the pictures of the package before away.
        assert_eq!(unsafe { lyra_reload_style(engine) }, LYRA_OK);
        assert!(shows(nothing), "a reload clears the table");
        upload([255, 0, 0, 255]);
        assert!(shows(red), "uploaded alone");

        // The next run of the same engine looks like this one.
        assert_eq!(unsafe { lyra_stop(engine) }, LYRA_OK);
        unsafe { *(&(*engine).shared).frame.lock().unwrap() = None };
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);
        assert!(shows(red), "kept for the next start");

        // Without the ones of a package that has been loaded again since.
        assert_eq!(unsafe { lyra_stop(engine) }, LYRA_OK);
        assert_eq!(unsafe { lyra_reload_style(engine) }, LYRA_OK);
        unsafe { *(&(*engine).shared).frame.lock().unwrap() = None };
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);
        assert!(draws(engine, |_| true));
        assert!(shows(nothing), "not brought back by a start");
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn what_an_engine_cannot_use_is_reported_once() {
        let package = Package::new(
            "unusable",
            r#"{"version":1,"text":{"family":"Definitely Not A Font 12345"}}"#,
        );
        let path = package.path();
        let events = Events::default();
        let user = &events as *const Events as *mut c_void;
        let engine = unsafe { lyra_create(&offscreen()) };
        unsafe { lyra_set_event_callback(engine, user, Some(collect)) };
        let reported = |what: &str| {
            let events = lock(&events);
            let errors = events.iter().filter(|(kind, _)| *kind == LYRA_EVENT_ERROR);
            errors.filter(|(_, json)| json.contains(what)).count()
        };
        // One that is loaded before the start, and one while the engine runs.
        for times in 1..=2 {
            assert_eq!(unsafe { lyra_set_style(engine, path.as_ptr()) }, LYRA_OK);
            let broken = b"not a picture";
            let code = unsafe { lyra_set_sprite(engine, 3, broken.as_ptr(), broken.len() as u32) };
            assert_eq!(code, LYRA_OK, "it is decoded later");
            if times == 1 {
                assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);
            }
            assert!(within_two_seconds(
                || reported("sprite 3 did not decode") == times
            ));
            // Nor does it come again with the frames that follow.
            for _ in 0..3 {
                unsafe { *(&(*engine).shared).frame.lock().unwrap() = None };
                assert!(draws(engine, |_| true));
            }
            assert_eq!(reported("Definitely Not A Font 12345"), times);
            assert_eq!(reported("sprite 3 did not decode"), times);
        }
        unsafe { lyra_destroy(engine) };
        let last = lock(&events).last().map(|(kind, _)| *kind);
        assert_eq!(last, Some(LYRA_EVENT_STOPPED), "it ends before it is gone");
    }

    #[test]
    fn every_refusal_says_why() {
        let refused = |call: &mut dyn FnMut() -> i32, code: i32, message: &str| {
            set_last_error("nothing");
            assert_eq!((call(), last_error().as_str()), (code, message));
        };
        let windowed = LyraOptions {
            flags: LYRA_FLAG_WINDOW,
            ..offscreen()
        };
        let (engine, windowed) = unsafe { (lyra_create(&offscreen()), lyra_create(&windowed)) };
        let nobody: *mut LyraEngine = std::ptr::null_mut();
        let (invalid, state) = (LYRA_E_INVALID, LYRA_E_STATE);
        let (no_text, no_bytes) = (std::ptr::null(), std::ptr::null::<u8>());
        let some_text = CString::new("x").unwrap();
        let some_text = some_text.as_ptr();
        let not_utf8 = [0xFFu8, 0];
        let not_utf8 = not_utf8.as_ptr() as *const c_char;
        let mut json: [c_char; 64] = [0; 64];
        let json = json.as_mut_ptr();
        let no_json = std::ptr::null_mut();
        let mut pixels = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
        let pixels = pixels.as_mut_ptr();
        let (w, h, row) = (WIDTH, HEIGHT, WIDTH * 4);
        unsafe {
            let none = "engine is null";
            refused(&mut || lyra_start(nobody), invalid, none);
            refused(&mut || lyra_stop(nobody), invalid, none);
            refused(
                &mut || lyra_set_event_callback(nobody, no_json as _, None),
                invalid,
                none,
            );
            refused(
                &mut || lyra_set_lyrics_text(nobody, some_text, 0),
                invalid,
                none,
            );
            refused(&mut || lyra_set_offset_ms(nobody, 5), invalid, none);
            refused(&mut || lyra_set_style(nobody, some_text), invalid, none);
            refused(&mut || lyra_reload_style(nobody), invalid, none);
            refused(&mut || lyra_style_json(nobody, json, 64), invalid, none);
            refused(&mut || lyra_set_sprite(nobody, 0, pixels, 4), invalid, none);
            refused(
                &mut || lyra_render_frame(nobody, w, h, -1, pixels, row),
                invalid,
                none,
            );

            let what = "lyrics text is null";
            refused(
                &mut || lyra_set_lyrics_text(engine, no_text, 0),
                invalid,
                what,
            );
            let what = "lyrics text is not UTF-8";
            refused(
                &mut || lyra_set_lyrics_text(engine, not_utf8, 0),
                invalid,
                what,
            );
            refused(
                &mut || lyra_set_style(engine, no_text),
                invalid,
                "style path is null",
            );
            let what = "style path is not UTF-8";
            refused(&mut || lyra_set_style(engine, not_utf8), invalid, what);
            let what = "no style package is loaded";
            refused(&mut || lyra_reload_style(engine), state, what);
            let what = "sprite bytes are null or empty";
            refused(
                &mut || lyra_set_sprite(engine, 0, no_bytes, 4),
                invalid,
                what,
            );
            refused(&mut || lyra_set_sprite(engine, 0, pixels, 0), invalid, what);
            let what = "style buffer is null or empty";
            refused(&mut || lyra_style_json(engine, no_json, 64), invalid, what);
            refused(&mut || lyra_style_json(engine, json, 0), invalid, what);

            let what = "frame buffer is null";
            let no_pixels = std::ptr::null_mut();
            refused(
                &mut || lyra_render_frame(engine, w, h, -1, no_pixels, row),
                invalid,
                what,
            );
            for (w, h) in [(w + 1, h), (w, h + 1)] {
                let what = format!("the engine renders {WIDTH}x{HEIGHT}, not {w}x{h}");
                let mut call = || lyra_render_frame(engine, w, h, -1, pixels, (w + 1) * 4);
                refused(&mut call, invalid, &what);
            }
            let what = "stride is smaller than one row of pixels";
            refused(
                &mut || lyra_render_frame(engine, w, h, -1, pixels, row - 1),
                invalid,
                what,
            );
            let what = "no frame has been rendered yet";
            refused(
                &mut || lyra_render_frame(engine, w, h, -1, pixels, row),
                state,
                what,
            );
            let what = "the engine was created without LYRA_FLAG_OFFSCREEN";
            refused(
                &mut || lyra_render_frame(windowed, w, h, -1, pixels, row),
                state,
                what,
            );

            assert_eq!(lyra_start(engine), LYRA_OK);
            refused(
                &mut || lyra_start(engine),
                state,
                "engine is already running",
            );
            lyra_destroy(engine);
            lyra_destroy(windowed);
        }
        let mut panics = || guarded("testing this", 7, || panic!("on purpose"));
        refused(&mut panics, 7, "panic while testing this");
    }

    #[test]
    fn the_flags_and_the_place_are_taken_over() {
        let taken = |flags: u32, top_fraction: f32| {
            let options = LyraOptions {
                flags,
                top_fraction,
                ..options()
            };
            let engine = unsafe { lyra_create(&options) };
            let opts = unsafe { (&(*engine).shared).opts.clone() };
            unsafe { lyra_destroy(engine) };
            opts
        };
        // What follows, looks up, has a window, has frames to copy, and merges.
        for (flags, wanted) in [
            (0, [false, false, false, true, true]),
            (LYRA_FLAG_FOLLOW, [true, false, false, true, true]),
            (LYRA_FLAG_RESOLVE, [false, true, false, true, true]),
            (LYRA_FLAG_WINDOW, [false, false, true, false, true]),
            (LYRA_FLAG_OFFSCREEN, [false, false, false, true, true]),
            (
                LYRA_FLAG_WINDOW | LYRA_FLAG_OFFSCREEN,
                [false, false, true, true, true],
            ),
            (
                LYRA_FLAG_KEEP_TRANSLATION_LINES,
                [false, false, false, true, false],
            ),
        ] {
            let opts = taken(flags, 0.5);
            let saw = [
                opts.follow,
                opts.resolve,
                opts.window,
                opts.offscreen,
                opts.merge_translations,
            ];
            assert_eq!(saw, wanted, "flags {flags}");
        }
        for (asked, wanted) in [
            (0.25, 0.25),
            (0.0, 0.55),
            (1.0, 0.55),
            (-0.5, 0.55),
            (1.5, 0.55),
            (f32::NAN, 0.55),
        ] {
            assert_eq!(taken(0, asked).top_fraction, wanted, "{asked}");
        }
    }

    #[test]
    fn what_the_host_names_goes_before_the_package() {
        let package = r##"{
            "version": 1,
            "text": { "size_px": 40 },
            "palette": { "sung": ["#010203", "#040506"], "unsung": "#070809", "idle": "#0A0B0C80" }
        }"##;
        let style = lyra_style::Style::from_json(package).unwrap();
        let theme = |opts: &Options| styled_theme(opts, &option_theme(opts), &style);
        let colours = |theme: &Theme| (theme.sung, theme.gradient, theme.unsung, theme.idle);

        let plain = theme(&Options::default());
        let (sung, gradient, unsung, idle) = colours(&plain);
        assert_eq!(plain.font_px, 40.0);
        assert_eq!(unsung, color_from_rgb(0x070809));
        assert!(gradient.is_some());

        let named = |opts: Options| theme(&opts);
        let white = color_from_rgb(0xFFFFFF);
        let larger = named(Options {
            font_px: 80.0,
            ..Options::default()
        });
        assert_eq!((larger.font_px, colours(&larger)), (80.0, colours(&plain)));
        assert_eq!(larger.translation_px, plain.translation_px * 2.0);
        let by_sung = named(Options {
            sung: Some(0xFFFFFF),
            ..Options::default()
        });
        assert_eq!(colours(&by_sung), (white, None, unsung, idle));
        let by_unsung = named(Options {
            unsung: Some(0xFFFFFF),
            ..Options::default()
        });
        assert_eq!(colours(&by_unsung), (sung, gradient, white, idle));
        let by_idle = named(Options {
            idle: Some(0xFFFFFF),
            ..Options::default()
        });
        let faint = white.with_alpha(Theme::default().idle.a);
        assert_eq!(colours(&by_idle), (sung, gradient, unsung, faint));
    }

    #[test]
    fn the_vertical_flag_outranks_the_package_layout() {
        let horizontal = lyra_style::Style::from_json(r#"{"version":1,"layout":{}}"#).unwrap();
        let vertical =
            lyra_style::Style::from_json(r#"{"version":1,"layout":{"writing_mode":"vertical"}}"#)
                .unwrap();
        let plain = Options::default();
        let flagged = Options {
            vertical: true,
            ..Options::default()
        };
        // Without the flag the default is horizontal, and a package can choose.
        assert_eq!(option_theme(&plain).writing_mode, WritingMode::Horizontal);
        assert_eq!(
            styled_theme(&plain, &option_theme(&plain), &horizontal).writing_mode,
            WritingMode::Horizontal
        );
        assert_eq!(
            styled_theme(&plain, &option_theme(&plain), &vertical).writing_mode,
            WritingMode::Vertical
        );
        // The flag is the host's explicit choice and wins both ways.
        assert_eq!(option_theme(&flagged).writing_mode, WritingMode::Vertical);
        assert_eq!(
            styled_theme(&flagged, &option_theme(&flagged), &horizontal).writing_mode,
            WritingMode::Vertical
        );
        assert_eq!(
            styled_theme(&flagged, &option_theme(&flagged), &vertical).writing_mode,
            WritingMode::Vertical
        );
        // LYRA_FLAG_VERTICAL reaches the runtime options from C.
        let options = LyraOptions {
            flags: LYRA_FLAG_VERTICAL,
            ..options()
        };
        let engine = unsafe { lyra_create(&options) };
        assert!(!engine.is_null());
        let opts = unsafe { (&(*engine).shared).opts.clone() };
        assert!(opts.vertical);
        assert_eq!(option_theme(&opts).writing_mode, WritingMode::Vertical);
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn an_engine_that_ended_by_itself_can_be_started_again() {
        let font = CString::new("C:/no/such/font.ttf").unwrap();
        let mut opts = offscreen();
        opts.font_path = font.as_ptr();
        let engine = unsafe { lyra_create(&opts) };
        let ends = || within_two_seconds(|| unsafe { lyra_is_running(engine) } == 0);

        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);
        assert!(ends(), "it cannot draw without the font");
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK, "started again");
        assert!(ends());
        assert_eq!(unsafe { lyra_stop(engine) }, LYRA_OK);

        assert_eq!(unsafe { lyra_stop(engine) }, LYRA_E_STATE);
        assert_eq!(last_error(), "engine is not running");
        unsafe { lyra_destroy(engine) };
    }

    #[cfg(windows)]
    #[test]
    fn a_package_names_its_font() {
        if FontSource::named("Georgia").is_none() {
            eprintln!("Georgia is not installed, skipping");
            return;
        }
        let plain = Package::new("font-plain", r#"{"version":1}"#);
        let named = Package::new(
            "font-named",
            r#"{"version":1,"text":{"family":"Georgia","italic":true}}"#,
        );
        let start = |package: &Package, options: LyraOptions| {
            let engine = unsafe { lyra_create(&options) };
            let path = package.path();
            assert_eq!(unsafe { lyra_set_style(engine, path.as_ptr()) }, LYRA_OK);
            assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);
            assert!(draws(engine, |pixels| pixels.iter().any(|byte| *byte != 0)));
            engine
        };
        let picture = |engine| {
            let pixels = frame(engine).unwrap();
            unsafe { lyra_destroy(engine) };
            pixels
        };
        let family = CString::new("Georgia").unwrap();
        let by_option = LyraOptions {
            font_family: family.as_ptr(),
            font_style: 2,
            ..offscreen()
        };
        let georgia = picture(start(&plain, by_option));
        let system = picture(start(&plain, offscreen()));
        assert!(georgia != system);

        // A package that was loaded before the start, and one loaded while the
        // engine runs.
        assert!(picture(start(&named, offscreen())) == georgia);
        let engine = start(&plain, offscreen());
        let path = named.path();
        assert_eq!(unsafe { lyra_set_style(engine, path.as_ptr()) }, LYRA_OK);
        assert!(draws(engine, |pixels| pixels == georgia));
        let path = plain.path();
        assert_eq!(unsafe { lyra_set_style(engine, path.as_ptr()) }, LYRA_OK);
        assert!(draws(engine, |pixels| pixels == system));
        unsafe { lyra_destroy(engine) };
    }

    #[cfg(windows)]
    #[test]
    fn the_font_comes_from_the_options_the_package_or_the_system() {
        let style = |text: &str| {
            let json = format!(r#"{{"version":1,"text":{text}}}"#);
            lyra_style::Style::from_json(&json).unwrap()
        };
        let Some(system) = FontSource::system() else {
            eprintln!("no system font, skipping");
            return;
        };
        let none = Options::default();
        assert_eq!(font_source(&none, None), Ok((system, None)));

        // A weight alone is enough, and the option and the package add up.
        let bold_system = FontSource::system_styled(true, false).unwrap();
        let bold = style(r#"{"bold":true}"#);
        let expected = Ok((bold_system.clone(), None));
        assert_eq!(font_source(&none, Some(&bold)), expected);
        let bold_option = Options {
            font_bold: true,
            ..Options::default()
        };
        assert_eq!(font_source(&bold_option, None), expected);

        // What the package names and this machine lacks is said once.
        let missing = style(r#"{"family":"Definitely Not A Font 12345","bold":true}"#);
        let (source, lacking) = font_source(&none, Some(&missing)).unwrap();
        assert_eq!(source, bold_system);
        assert!(lacking.unwrap().contains("Definitely Not A Font"));

        let (Some(arial), Some(georgia)) = (
            FontSource::styled("Arial", false, true),
            FontSource::styled("Georgia", false, true),
        ) else {
            eprintln!("Arial or Georgia is not installed, skipping the rest");
            return;
        };
        let package = style(r#"{"family":"Arial","italic":true,"fallback_family":"Yu Gothic"}"#);
        let expected = arial.with_fallback(Some("Yu Gothic"));
        assert_eq!(font_source(&none, Some(&package)), Ok((expected, None)));

        // A family of the host wins, in the style the package asks for.
        let family = |family: &str| Options {
            font_family: Some(family.into()),
            ..Options::default()
        };
        let expected = georgia.with_fallback(Some("Yu Gothic"));
        let found = font_source(&family("Georgia"), Some(&package));
        assert_eq!(found, Ok((expected, None)));
        assert!(font_source(&family("Definitely Not A Font 12345"), None).is_err());

        // A file of the host is what it is.
        let file = Options {
            font_path: Some("C:/some.ttf".into()),
            ..family("Georgia")
        };
        let expected = FontSource::new("C:/some.ttf").with_fallback(Some("Yu Gothic"));
        assert_eq!(font_source(&file, Some(&package)), Ok((expected, None)));
    }

    /// An engine's state without its threads, and what it tells the host.
    fn watched(events: &Events) -> Shared {
        let shared = Shared::new(Options {
            width: WIDTH,
            height: HEIGHT,
            resolve: false,
            window: false,
            offscreen: true,
            ..Options::default()
        });
        *lock(&shared.callback) = Some((events as *const Events as usize, Some(collect)));
        shared
    }

    fn kinds(events: &Events) -> Vec<i32> {
        lock(events).iter().map(|(kind, _)| *kind).collect()
    }

    #[test]
    fn a_panic_in_the_runtime_thread_ends_the_run_and_is_reported() {
        let events = Events::default();
        let shared = watched(&events);
        shared.running.store(true, Ordering::SeqCst);
        runtime(&shared, |_| panic!("boom {}", 7));
        assert!(!shared.running.load(Ordering::SeqCst));
        assert_eq!(kinds(&events), [LYRA_EVENT_ERROR, LYRA_EVENT_STOPPED]);
        assert!(lock(&events)[0].1.contains("boom 7"));

        lock(&events).clear();
        runtime(&shared, |_| panic!("plain"));
        assert!(lock(&events)[0].1.contains("plain"));
        lock(&events).clear();
        runtime(&shared, |_| Ok(()));
        assert_eq!(kinds(&events), [LYRA_EVENT_STOPPED]);
    }

    /// The contract forbids it, but it must not hang the host either.
    #[test]
    fn a_start_from_the_callback_is_refused() {
        struct Host {
            engine: std::sync::atomic::AtomicPtr<LyraEngine>,
            answer: std::sync::atomic::AtomicI32,
        }
        unsafe extern "C" fn restart(user: *mut c_void, kind: i32, _json: *const c_char) {
            let host = &*(user as *const Host);
            if kind == LYRA_EVENT_STOPPED {
                let answer = lyra_start(host.engine.load(Ordering::SeqCst));
                host.answer.store(answer, Ordering::SeqCst);
            }
        }
        let font = CString::new("C:/no/such/font.ttf").unwrap();
        let mut opts = offscreen();
        opts.font_path = font.as_ptr();
        let engine = unsafe { lyra_create(&opts) };
        let host = Host {
            engine: engine.into(),
            answer: 1.into(),
        };
        let user = &host as *const Host as *mut c_void;
        unsafe { lyra_set_event_callback(engine, user, Some(restart)) };
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);
        let answered = || host.answer.load(Ordering::SeqCst) == LYRA_E_STATE;
        assert!(within_two_seconds(answered));
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn a_stop_does_not_wait_for_a_slow_lookup() {
        let (begin, begun) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let lookups = Lookups::start(move |_| {
            begin.send(()).unwrap();
            let _ = released.recv();
            None
        });
        let lookups = lookups.unwrap();
        lookups.request(lyra_resolve::TrackKey::new("slow", ""));
        begun.recv().unwrap();
        let start = Instant::now();
        drop(lookups);
        assert!(start.elapsed() < Duration::from_secs(5));
        drop(release);
        // What a library with such a thread in it relies on.
        assert_eq!(stay_loaded(), cfg!(windows));
    }

    #[test]
    fn a_lookup_that_panics_is_not_the_last_one() {
        let lookups = Lookups::start(|key| {
            assert_ne!(key.title, "broken", "on purpose");
            found("words")
        });
        let lookups = lookups.unwrap();
        for (title, known) in [("broken", false), ("known", true)] {
            lookups.request(lyra_resolve::TrackKey::new(title, ""));
            let answer = lookups.results.recv_timeout(Duration::from_secs(10));
            let (key, found) = answer.unwrap();
            assert_eq!((key.title.as_str(), found.is_some()), (title, known));
        }
    }

    #[test]
    fn only_the_last_of_the_songs_that_were_skipped_is_looked_up() {
        let (begin, begun) = mpsc::channel();
        let (go, gone) = mpsc::channel::<()>();
        let lookups = Lookups::start(move |_| {
            begin.send(()).unwrap();
            gone.recv().unwrap();
            None
        });
        let lookups = lookups.unwrap();
        let request = |title: &str| lookups.request(lyra_resolve::TrackKey::new(title, ""));
        let answered = || {
            let answer = lookups.results.recv_timeout(Duration::from_secs(10));
            answer.map(|(key, _)| key.title).ok()
        };
        request("first");
        begun.recv().unwrap();
        // While that is under way, the listener goes on.
        request("second");
        request("third");
        request("fourth");
        go.send(()).unwrap();
        go.send(()).unwrap();
        assert_eq!(answered(), Some("first".into()));
        assert_eq!(answered(), Some("fourth".into()));
        assert!(lookups.results.try_recv().is_err());
    }

    #[test]
    fn a_lookup_thread_with_nothing_to_do_ends_with_the_run() {
        let inside = Arc::new(());
        let held = Arc::clone(&inside);
        let lookups = Lookups::start(move |_| {
            let _ = &held;
            None
        });
        drop(lookups.unwrap());
        assert_eq!(Arc::strong_count(&inside), 1, "the thread is gone");
    }

    fn found(text: &str) -> Option<lyra_resolve::Resolved> {
        let raw = format!("[00:01.00]{text}\n");
        Some(lyra_resolve::Resolved {
            lyrics: lyra_parse::parse(&raw).unwrap(),
            source: lyra_resolve::Source::LrclibExact,
            detail: String::new(),
            cache_error: None,
            raw,
        })
    }

    fn words(shared: &Shared) -> Option<String> {
        let shown = lock(&shared.lyrics);
        shown.as_ref().map(|lyrics| lyrics.lines[0].text.clone())
    }

    /// What a player publishes when it plays this.
    fn published(key: &lyra_resolve::TrackKey) -> lyra_smtc::MediaInfo {
        lyra_smtc::MediaInfo {
            title: key.title.clone(),
            artist: key.artist.clone(),
            album: key.album.clone(),
            duration_ms: key.duration_ms,
            ..lyra_smtc::MediaInfo::default()
        }
    }

    #[test]
    fn a_length_published_late_keeps_what_is_on_screen() {
        let events = Events::default();
        let shared = watched(&events);
        let mut following = Following::default();
        let early = lyra_resolve::TrackKey::new("song", "artist");
        let late = lyra_resolve::TrackKey {
            album: "album".into(),
            duration_ms: Some(200_000),
            ..early.clone()
        };
        let wanted = following.on_session(&shared, published(&early));
        assert_eq!(wanted, Some(early.clone()));
        following.take_result(&shared, (early, found("first")));

        // Looked up again, because more is known now.
        lock(&events).clear();
        let wanted = following.on_session(&shared, published(&late));
        assert_eq!(wanted, Some(late.clone()));
        assert_eq!(words(&shared), Some("first".into()));
        assert_eq!(kinds(&events), [LYRA_EVENT_TRACK], "the words stay");
        assert_eq!(following.on_session(&shared, published(&late)), None);
        following.take_result(&shared, (late.clone(), found("better")));
        assert_eq!(words(&shared), Some("better".into()));

        // The next song starts with nothing.
        let next = lyra_resolve::TrackKey::new("next song", "artist");
        lock(&events).clear();
        following.on_session(&shared, published(&next));
        assert_eq!(words(&shared), None);
        assert_eq!(following.lookup, Lookup::Looking);
        assert_eq!(kinds(&events), [LYRA_EVENT_TRACK, LYRA_EVENT_LYRICS]);

        // So does the time after the player has gone, and the same song is looked
        // up when it comes back.
        following.take_result(&shared, (next.clone(), found("next")));
        following.on_closed(&shared);
        assert_eq!(words(&shared), None);
        assert_eq!(following.lookup, Lookup::Idle);
        assert_eq!(kinds(&events).last(), Some(&LYRA_EVENT_CLOSED));
        following.take_result(&shared, (next.clone(), found("too late")));
        assert_eq!(words(&shared), None);
        let wanted = following.on_session(&shared, published(&next));
        assert_eq!(wanted, Some(next));
    }

    /// The words cannot be set from inside the callback by contract, but a thread of
    /// the host may be as quick as that.
    #[test]
    fn words_set_in_answer_to_a_new_track_stay() {
        struct Host {
            shared: Shared,
            heard: Mutex<Vec<i32>>,
        }
        unsafe extern "C" fn answer(user: *mut c_void, kind: i32, _json: *const c_char) {
            let host = &*(user as *const Host);
            lock(&host.heard).push(kind);
            if kind == LYRA_EVENT_TRACK {
                assert_eq!(words(&host.shared), None, "the old ones are gone");
                let own = found("own words").map(|found| Arc::new(found.lyrics));
                *lock(&host.shared.lyrics) = own;
            }
        }
        let host = Host {
            shared: watched(&Events::default()),
            heard: Mutex::default(),
        };
        let user = &host as *const Host as usize;
        *lock(&host.shared.callback) = Some((user, Some(answer)));
        *lock(&host.shared.lyrics) = found("old words").map(|found| Arc::new(found.lyrics));
        let song = lyra_resolve::TrackKey::new("song", "artist");
        Following::default().on_session(&host.shared, published(&song));
        assert_eq!(words(&host.shared), Some("own words".into()));
        assert_eq!(*lock(&host.heard), [LYRA_EVENT_TRACK, LYRA_EVENT_LYRICS]);
    }

    #[test]
    fn the_engine_follows_a_session_from_song_to_song() {
        let events = Events::default();
        let shared = watched(&events);
        let (player, session) = mpsc::channel();
        let publish = |title: &str, duration_ms| {
            let info = lyra_smtc::MediaInfo {
                title: title.into(),
                artist: "artist".into(),
                duration_ms,
                ..lyra_smtc::MediaInfo::default()
            };
            player.send(lyra_smtc::Event::Session(info)).unwrap();
        };
        let saw = |kind: i32, count: usize| {
            within_two_seconds(|| {
                kinds(&events).iter().filter(|seen| **seen == kind).count() == count
            })
        };
        let set =
            |text: &str| *lock(&shared.lyrics) = found(text).map(|found| Arc::new(found.lyrics));
        std::thread::scope(|scope| {
            let engine = scope.spawn(|| drive(&shared, Some(session)));
            publish("one", None);
            assert!(saw(LYRA_EVENT_TRACK, 1));
            set("own words");
            publish("one", Some(200_000));
            assert!(saw(LYRA_EVENT_TRACK, 2));
            // The event before this one has been dealt with when it arrives.
            player
                .send(lyra_smtc::Event::Error("marker".into()))
                .unwrap();
            assert!(saw(LYRA_EVENT_ERROR, 1));
            assert_eq!(words(&shared), Some("own words".into()));

            publish("two", Some(200_000));
            assert!(saw(LYRA_EVENT_LYRICS, 2));
            assert_eq!(words(&shared), None);
            set("own words");
            player.send(lyra_smtc::Event::Closed).unwrap();
            assert!(saw(LYRA_EVENT_CLOSED, 1));
            assert_eq!(words(&shared), None);
            shared.stop.store(true, Ordering::SeqCst);
            assert_eq!(engine.join().unwrap(), Ok(()));
        });
    }

    #[test]
    fn the_cover_of_the_song_before_goes_after_a_moment() {
        let Some(font) = FontSource::system() else {
            eprintln!("no system font, skipping");
            return;
        };
        let mut renderer = Renderer::new(64, 64, &font).unwrap();
        let picture = |rgba: [u8; 4]| Some(lyra_render::png::encode(8, 8, &rgba.repeat(64)));
        let (red, blue) = ([220, 30, 30, 255], [30, 30, 220, 255]);
        let is_red = |renderer: &Renderer| renderer.accent().map(|accent| accent.r > accent.b);
        let wait = lyra_smtc::COVER_WAIT;
        let start = Instant::now();
        let mut cover = Cover {
            fresh: picture(red),
            expires: None,
        };
        assert!(cover.update(&mut renderer, start));
        assert_eq!(is_red(&renderer), Some(true));

        // The next cover may be on its way, so nothing flashes.
        cover.outdated(start);
        assert!(cover.update(&mut renderer, start + wait / 2));
        assert_eq!(is_red(&renderer), Some(true));
        assert!(cover.update(&mut renderer, start + wait));
        assert!(!renderer.has_artwork());

        // A broken one is reported, and takes the cover before it away.
        cover.fresh = picture(red);
        assert!(cover.update(&mut renderer, start));
        cover.fresh = Some(b"not a picture".to_vec());
        assert!(!cover.update(&mut renderer, start));
        assert!(!renderer.has_artwork());
        // One that came before the change belongs to the song before.
        cover.fresh = picture(blue);
        assert!(cover.update(&mut renderer, start));
        cover.fresh = picture(red);
        cover.outdated(start);
        assert!(cover.update(&mut renderer, start + wait / 2));
        assert_eq!(is_red(&renderer), Some(false));
        assert!(cover.update(&mut renderer, start + wait));
        assert!(!renderer.has_artwork());
        // One that comes in time stays.
        cover.outdated(start);
        cover.fresh = picture(blue);
        assert!(cover.update(&mut renderer, start + wait / 2));
        assert!(cover.update(&mut renderer, start + wait * 2));
        assert_eq!(is_red(&renderer), Some(false));
    }

    #[test]
    fn the_hosts_own_picture_is_not_replaced_by_a_cover() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("abi-art-{}.png", std::process::id()));
        let picture = |rgba: [u8; 4]| lyra_render::png::encode(8, 8, &rgba.repeat(64));
        // What is in the middle of the frame once the player's cover has come, the
        // blue and the red of a pixel of the backdrop, and what the host is told.
        let backdrop = |art_path: Option<&std::path::Path>, cover: &[u8]| {
            let events = Events::default();
            let mut shared = watched(&events);
            shared.opts.art_path = art_path.map(|path| path.to_str().unwrap().to_string());
            let (player, session) = mpsc::channel();
            let pixel = || {
                let frame = lock(&shared.frame).clone()?;
                let at = (((HEIGHT - 8) * WIDTH + WIDTH / 2) * 4) as usize;
                Some((frame.pixels[at], frame.pixels[at + 2]))
            };
            let mut seen = None;
            std::thread::scope(|scope| {
                let engine = scope.spawn(|| drive(&shared, Some(session)));
                let bytes = cover.to_vec();
                let id = "song|artist".to_string();
                player
                    .send(lyra_smtc::Event::Artwork { id, bytes })
                    .unwrap();
                // The second frame after the event has been dealt with.
                player
                    .send(lyra_smtc::Event::Error("marker".into()))
                    .unwrap();
                let marked = || {
                    let events = lock(&events);
                    events.iter().any(|(_, json)| json.contains("marker"))
                };
                assert!(within_two_seconds(marked));
                *lock(&shared.frame) = None;
                assert!(within_two_seconds(|| lock(&shared.frame).is_some()));
                *lock(&shared.frame) = None;
                assert!(within_two_seconds(|| {
                    seen = pixel();
                    seen.is_some()
                }));
                shared.stop.store(true, Ordering::SeqCst);
                assert_eq!(engine.join().unwrap(), Ok(()));
            });
            let (blue, red) = seen.unwrap();
            let told = lock(&events);
            let told = told.iter().filter(|(_, json)| json.contains("artwork"));
            let told: Vec<_> = told
                .map(|(kind, json)| {
                    assert_eq!(*kind, LYRA_EVENT_ERROR);
                    let json: serde_json::Value = serde_json::from_str(json).unwrap();
                    json["message"].as_str().unwrap().to_string()
                })
                .collect();
            (blue, red, told)
        };
        let cover = picture([220, 30, 30, 255]);
        std::fs::write(&file, picture([30, 30, 220, 255])).unwrap();
        let (blue, red, told) = backdrop(Some(&file), &cover);
        assert!(blue > red, "the host's picture: {blue} {red}");
        assert!(told.is_empty(), "{told:?}");

        // Without one that can be drawn, the player's it is.
        let path = file.display();
        std::fs::write(&file, "not a picture").unwrap();
        let (blue, red, told) = backdrop(Some(&file), &cover);
        assert!(red > blue, "it is broken: {blue} {red}");
        assert_eq!(told, [format!("cannot decode artwork {path}")]);
        let _ = std::fs::remove_file(&file);
        let (blue, red, told) = backdrop(Some(&file), &cover);
        assert!(red > blue, "there is no file: {blue} {red}");
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].starts_with(&format!("cannot read artwork {path}: ")));
        let (blue, red, told) = backdrop(None, &cover);
        assert!(red > blue, "the cover: {blue} {red}");
        assert!(told.is_empty(), "{told:?}");
        let (_, _, told) = backdrop(None, b"not a picture");
        assert_eq!(told, ["artwork did not decode"]);
    }

    #[test]
    fn the_translation_goes_with_the_size_of_the_text() {
        let default = Theme::default();
        let proportion = default.translation_px / default.font_px;
        let sizes = |font_px: f32, height: u32| {
            let theme = option_theme(&Options {
                font_px,
                height,
                ..Options::default()
            });
            assert!((theme.translation_px / theme.font_px - proportion).abs() < 0.001);
            theme.font_px
        };
        assert_eq!(sizes(0.0, 300), 33.0);
        assert_eq!(sizes(0.0, 2000), 120.0);
        assert_eq!(sizes(100.0, 300), 100.0);
        assert_eq!(sizes(2.0, 300), 8.0);
    }

    #[test]
    fn a_package_reports_its_warnings_on_every_load() {
        let package = Package::new("warnings", r#"{"version":1,"no-such-field":1}"#);
        let events = Events::default();
        let engine = unsafe { lyra_create(&offscreen()) };
        let user = &events as *const Events as *mut c_void;
        unsafe { lyra_set_event_callback(engine, user, Some(collect)) };
        let warnings = || events.lock().unwrap().len();
        let path = package.path();
        assert_eq!(unsafe { lyra_set_style(engine, path.as_ptr()) }, LYRA_OK);
        assert_eq!(warnings(), 1);
        assert_eq!(unsafe { lyra_reload_style(engine) }, LYRA_OK);
        assert_eq!(warnings(), 2);
        assert!(events.lock().unwrap()[1].1.contains("no-such-field"));
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn a_package_is_loaded_from_its_folder_as_well() {
        let package = Package::new("folder", r#"{"version":1,"name":"By Folder"}"#);
        let engine = unsafe { lyra_create(&offscreen()) };
        let folder = CString::new(package.0.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { lyra_set_style(engine, folder.as_ptr()) }, LYRA_OK);
        assert_eq!(unsafe { lyra_reload_style(engine) }, LYRA_OK);
        unsafe { lyra_destroy(engine) };
    }

    /// The module docs promise it, and the C header does too.
    #[test]
    fn every_entry_point_catches_a_panic() {
        let source = include_str!("lib.rs");
        let exports = source.split("#[no_mangle]").skip(1);
        let mut count = 0;
        // This test names the attribute as well, so the last pieces are not exports.
        for export in exports.filter(|text| text.trim_start().starts_with("pub ")) {
            let body = export.split("\n}\n").next().unwrap();
            let name = body.split('(').next().unwrap().trim();
            let guarded = body.contains("guarded(") || body.contains("on_engine(");
            // The one that only returns a number.
            let trivial = body.contains("ABI_VERSION");
            assert!(guarded || trivial, "{name} lets a panic out");
            count += 1;
        }
        assert_eq!(count, 15);
    }

    #[test]
    fn the_c_header_has_every_constant_and_every_function() {
        let source = include_str!("lib.rs");
        let header = include_str!("../include/lyra_overlay.h");
        for line in source.lines() {
            let Some(constant) = line.strip_prefix("pub const ") else {
                continue;
            };
            let (name, rest) = constant.split_once(':').unwrap();
            let value = rest.split_once('=').unwrap().1.trim_end_matches(';').trim();
            let name = if name == "ABI_VERSION" {
                "LYRA_ABI_VERSION"
            } else {
                name
            };
            let define = format!("#define {name} ");
            let found = header.lines().find_map(|line| line.strip_prefix(&define));
            let found = found.unwrap_or_else(|| panic!("the header lacks {name}"));
            let found = found.split("/*").next().unwrap().trim();
            let found = found.trim_matches(|c| matches!(c, '(' | ')' | 'u'));
            assert_eq!(found, value, "{name}");
        }
        for export in source.split("#[no_mangle]").skip(1) {
            let Some((_, name)) = export.split_once("extern \"C\" fn lyra_") else {
                continue;
            };
            let name = format!("lyra_{}(", name.split('(').next().unwrap());
            assert!(header.contains(&name), "the header lacks {name})");
        }
    }

    #[test]
    fn version_is_stable() {
        assert_eq!(lyra_abi_version(), ABI_VERSION);
    }

    #[test]
    fn null_options_are_rejected() {
        let engine = unsafe { lyra_create(std::ptr::null()) };
        assert!(engine.is_null());
        let error = lyra_last_error();
        assert!(!error.is_null());
    }

    #[test]
    fn small_struct_size_is_rejected() {
        let mut opts = options();
        opts.struct_size = 4;
        let engine = unsafe { lyra_create(&opts) };
        assert!(engine.is_null());
    }

    #[test]
    fn create_start_stop_destroy() {
        let opts = options();
        let engine = unsafe { lyra_create(&opts) };
        assert!(!engine.is_null());
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);
        assert_eq!(unsafe { lyra_is_running(engine) }, 1);
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_E_STATE, "double start");
        assert_eq!(unsafe { lyra_stop(engine) }, LYRA_OK);
        assert_eq!(unsafe { lyra_is_running(engine) }, 0);
        assert_eq!(unsafe { lyra_stop(engine) }, LYRA_E_STATE, "double stop");
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn destroy_without_start_is_safe() {
        let opts = options();
        let engine = unsafe { lyra_create(&opts) };
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn null_engine_is_rejected_everywhere() {
        let null = std::ptr::null_mut();
        assert_eq!(unsafe { lyra_start(null) }, LYRA_E_INVALID);
        assert_eq!(unsafe { lyra_stop(null) }, LYRA_E_INVALID);
        assert_eq!(unsafe { lyra_set_offset_ms(null, 5) }, LYRA_E_INVALID);
        assert_eq!(unsafe { lyra_is_running(null) }, 0);
        unsafe { lyra_destroy(null) };
    }

    #[test]
    fn a_lookup_only_changes_the_words_of_its_own_song() {
        let track = |title: &str, duration_ms| lyra_resolve::TrackKey {
            title: title.into(),
            artist: "someone".into(),
            album: String::new(),
            duration_ms,
        };
        let engine = unsafe { lyra_create(&options()) };
        assert!(!engine.is_null());
        let shared = unsafe { &(*engine).shared };
        let words = || words(shared);
        let mut following = Following {
            lookup: Lookup::Looking,
            ..Following::default()
        };
        let mut take = |playing: &lyra_resolve::TrackKey, result: LookupResult| {
            following.key = Some(playing.clone());
            following.take_result(shared, result);
            following.lookup
        };

        // Song A's lookup ends while song B is playing.
        let b = track("B", Some(200_000));
        assert_eq!(take(&b, (track("A", None), found("a"))), Lookup::Looking);
        assert_eq!(words(), None);
        assert_eq!(take(&b, (track("A", None), None)), Lookup::Looking);

        // B's first lookup was made before the player published the length. The
        // second one knows it, and finds no such recording.
        assert_eq!(take(&b, (track("B", None), found("b"))), Lookup::Found);
        assert_eq!(words(), Some("b".into()));
        assert_eq!(take(&b, (b.clone(), None)), Lookup::Missing);
        assert_eq!(words(), None);

        // The host's own words are not the lookup's to take away.
        let own = CString::new("[00:01.00]own").unwrap();
        unsafe { lyra_set_lyrics_text(engine, own.as_ptr(), 0) };
        assert_eq!(take(&b, (b.clone(), None)), Lookup::Missing);
        assert_eq!(words(), Some("own".into()));
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn lyrics_text_is_validated() {
        let opts = options();
        let engine = unsafe { lyra_create(&opts) };
        assert!(!engine.is_null());

        let good = CString::new("[00:01.00]hello\n[00:02.00]world\n").unwrap();
        assert_eq!(
            unsafe { lyra_set_lyrics_text(engine, good.as_ptr(), 0) },
            LYRA_OK
        );

        let bad = CString::new("not a lyric file").unwrap();
        assert_eq!(
            unsafe { lyra_set_lyrics_text(engine, bad.as_ptr(), 0) },
            LYRA_E_INVALID
        );
        assert!(!lyra_last_error().is_null());

        assert_eq!(
            unsafe { lyra_set_lyrics_text(engine, std::ptr::null(), 0) },
            LYRA_E_INVALID
        );
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn explicit_format_is_honoured() {
        let opts = options();
        let engine = unsafe { lyra_create(&opts) };
        let syllable = CString::new("[4]Hold (0,400)the (400,300)note(700,500)\n").unwrap();
        // Auto-detection would also work; forcing the format must too.
        assert_eq!(
            unsafe { lyra_set_lyrics_text(engine, syllable.as_ptr(), 2) },
            LYRA_OK
        );
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn the_offset_moves_the_words_while_the_engine_runs() {
        let events = Events::default();
        let user = &events as *const Events as *mut c_void;
        let engine = unsafe { lyra_create(&offscreen()) };
        unsafe { lyra_set_event_callback(engine, user, Some(collect)) };
        let words = CString::new("[00:00.00]at once\n[10:00.00]much later\n").unwrap();
        let code = unsafe { lyra_set_lyrics_text(engine, words.as_ptr(), 1) };
        assert_eq!(code, LYRA_OK);
        let came = |count: usize, text: &str| {
            within_two_seconds(|| {
                let events = lock(&events);
                let lines = events.iter().filter(|(kind, _)| *kind == LYRA_EVENT_LINE);
                let lines: Vec<_> = lines.map(|(_, json)| json).collect();
                lines.len() == count && lines[count - 1].contains(text)
            })
        };
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);
        assert!(came(1, "at once"));
        // Like [offset:] in LRC: a positive one brings the words earlier.
        assert_eq!(unsafe { lyra_set_offset_ms(engine, 600_000) }, LYRA_OK);
        assert!(came(2, "much later"));
        assert_eq!(unsafe { lyra_set_offset_ms(engine, 0) }, LYRA_OK);
        assert!(came(3, "at once"));
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn line_payload_carries_words_ruby_and_romanization() {
        use lyra_model::{Line, Role, Ruby, Syllable};

        let mut line = Line::from_syllables(
            vec![
                Syllable::new("Hel", 1_000, 300),
                Syllable::new("lo", 1_300, 200),
            ],
            Role::DuetLeft,
        );
        line.translation = Some("你好".into());
        line.romanization = Some("haro".into());
        line.ruby.push(Ruby {
            start: 0,
            len: 2,
            reading: "ハロー".into(),
        });

        let payload = line_payload(3, &line);
        assert_eq!(payload["index"], 3);
        assert_eq!(payload["text"], "Hello");
        assert_eq!(payload["start_ms"], 1_000);
        assert_eq!(payload["end_ms"], 1_500);
        assert_eq!(payload["translation"], "你好");
        assert_eq!(payload["romanization"], "haro");
        assert_eq!(payload["role"], "duet-left");
        assert_eq!(payload["words"][0]["text"], "Hel");
        assert_eq!(payload["words"][0]["start_ms"], 1_000);
        assert_eq!(payload["words"][0]["end_ms"], 1_300);
        assert_eq!(payload["words"][1]["start_ms"], 1_300);
        assert_eq!(payload["ruby"][0]["reading"], "ハロー");
        assert_eq!(payload["ruby"][0]["start"], 0);
        assert_eq!(payload["ruby"][0]["len"], 2);
    }
    /// The offscreen path end to end: a frame appears, and it has pixels.
    #[test]
    fn sprite_uploads_are_queued_and_validated() {
        let mut opts = options();
        opts.flags = 16;
        opts.width = 64;
        opts.height = 32;
        let engine = unsafe { lyra_create(&opts) };
        let png = lyra_render::png::encode(1, 1, &[255, 0, 0, 255]);
        assert_eq!(
            unsafe { lyra_set_sprite(engine, 0, png.as_ptr(), png.len() as u32) },
            LYRA_OK
        );
        // Null and empty payloads are refused rather than queued.
        assert_eq!(
            unsafe { lyra_set_sprite(engine, 0, std::ptr::null(), 4) },
            LYRA_E_INVALID
        );
        assert_eq!(
            unsafe { lyra_set_sprite(engine, 0, png.as_ptr(), 0) },
            LYRA_E_INVALID
        );
        unsafe { lyra_destroy(engine) };
    }
    #[test]
    fn an_offscreen_engine_produces_a_frame() {
        let mut opts = options();
        opts.flags = 16; // LYRA_FLAG_OFFSCREEN, no window, no session.
        opts.width = 320;
        opts.height = 120;
        let engine = unsafe { lyra_create(&opts) };
        assert!(!engine.is_null(), "engine created");

        let lyrics = CString::new("[00:00.00]Hello frame\n[00:05.00]Second line\n").unwrap();
        assert_eq!(
            unsafe { lyra_set_lyrics_text(engine, lyrics.as_ptr(), 1) },
            LYRA_OK
        );
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);

        let mut buffer = vec![0u8; 320 * 120 * 4];
        let mut painted = false;
        let deadline = Instant::now() + FRAME_PATIENCE;
        loop {
            let code =
                unsafe { lyra_render_frame(engine, 320, 120, 0, buffer.as_mut_ptr(), 320 * 4) };
            if code == LYRA_OK {
                painted = buffer.iter().any(|b| *b != 0);
                if painted {
                    break;
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            painted,
            "a frame with visible pixels arrived; engine running: {}",
            unsafe { lyra_is_running(engine) }
        );

        // A size the engine was not created for is refused rather than stretched.
        let code = unsafe { lyra_render_frame(engine, 640, 240, 0, buffer.as_mut_ptr(), 640 * 4) };
        assert_eq!(code, LYRA_E_INVALID);
        // A stride narrower than a row is refused too.
        let code =
            unsafe { lyra_render_frame(engine, 320, 120, 0, buffer.as_mut_ptr(), 320 * 4 - 4) };
        assert_eq!(code, LYRA_E_INVALID);

        assert_eq!(unsafe { lyra_stop(engine) }, LYRA_OK);
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn a_style_package_loads_and_reports_its_name() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/style-tests")
            .join(format!("ok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("style.json");
        std::fs::write(
            &path,
            r#"{"version":1,"name":"Test Package","text":{"size_px":33}}"#,
        )
        .unwrap();
        let opts = options();
        let engine = unsafe { lyra_create(&opts) };
        let text = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { lyra_set_style(engine, text.as_ptr()) }, LYRA_OK);

        let mut buffer = [0i8; 128];
        assert_eq!(
            unsafe { lyra_style_json(engine, buffer.as_mut_ptr(), buffer.len() as u32) },
            LYRA_OK
        );
        let json = unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) }
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(json, r#"{"loaded":true,"name":"Test Package"}"#);

        // It takes a byte for the end as well.
        let describe = |capacity: usize| {
            let mut buffer = vec![1 as c_char; json.len() + 8];
            let out = buffer.as_mut_ptr();
            let code = unsafe { lyra_style_json(engine, out, capacity as u32) };
            (code, buffer)
        };
        let (code, buffer) = describe(json.len());
        assert_eq!((code, buffer), (LYRA_E_INVALID, vec![1; json.len() + 8]));
        assert_eq!(last_error(), "style buffer is too small");
        let (code, buffer) = describe(json.len() + 1);
        assert_eq!(
            (code, &buffer[json.len()..]),
            (LYRA_OK, &[0, 1, 1, 1, 1, 1, 1, 1][..])
        );
        unsafe { lyra_destroy(engine) };

        let engine = unsafe { lyra_create(&opts) };
        let mut buffer = [0; 128];
        let code = unsafe { lyra_style_json(engine, buffer.as_mut_ptr(), 128) };
        let json = unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) };
        assert_eq!(
            (code, json.to_str()),
            (LYRA_OK, Ok(r#"{"loaded":false,"name":""}"#))
        );
        unsafe { lyra_destroy(engine) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_style_package_is_refused_with_a_reason() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/style-tests")
            .join(format!("bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("style.json");
        std::fs::write(&path, "{\"version\": 7}").unwrap();
        let opts = options();
        let engine = unsafe { lyra_create(&opts) };
        let text = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(
            unsafe { lyra_set_style(engine, text.as_ptr()) },
            LYRA_E_INVALID
        );
        let message = unsafe { std::ffi::CStr::from_ptr(lyra_last_error()) }
            .to_str()
            .unwrap()
            .to_string();
        assert!(message.contains("schema version"), "saw {message}");
        unsafe { lyra_destroy(engine) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reloading_without_a_package_is_a_state_error() {
        let opts = options();
        let engine = unsafe { lyra_create(&opts) };
        assert_eq!(unsafe { lyra_reload_style(engine) }, LYRA_E_STATE);
        unsafe { lyra_destroy(engine) };
    }
    #[test]
    fn events_reach_the_callback() {
        unsafe extern "C" fn on_event(user: *mut c_void, kind: i32, _json: *const c_char) {
            let counter = user as *mut std::sync::atomic::AtomicUsize;
            if !counter.is_null() {
                let counter = &*counter;
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = kind;
            }
        }

        let counter = std::sync::atomic::AtomicUsize::new(0);
        let opts = options();
        let engine = unsafe { lyra_create(&opts) };
        let user = &counter as *const _ as *mut c_void;
        assert_eq!(
            unsafe { lyra_set_event_callback(engine, user, Some(on_event)) },
            LYRA_OK
        );
        assert_eq!(unsafe { lyra_start(engine) }, LYRA_OK);

        // READY is emitted once the runtime thread is up; STOPPED on shutdown.
        for _ in 0..200 {
            if counter.load(Ordering::SeqCst) > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(unsafe { lyra_stop(engine) } == LYRA_OK);
        let seen = counter.load(Ordering::SeqCst);
        assert!(seen >= 2, "expected READY and STOPPED, saw {seen}");
        unsafe { lyra_destroy(engine) };
    }

    #[test]
    fn appended_fields_are_optional() {
        let offsets = appended_offsets();
        assert_eq!(offsets.required, offsets.font_family);
        assert!(std::mem::size_of::<LyraOptions>() > offsets.required);

        let sample = options();
        let base = &sample as *const LyraOptions;
        // A caller that stops at the original fields gets the defaults.
        let size = offsets.required as u32;
        let px = unsafe { read_appended(base, offsets.font_px, size, 0.0f32) };
        assert_eq!(px, 0.0);
        let sung = unsafe { read_appended(base, offsets.sung, size, 0u32) };
        assert_eq!(sung, 0);

        // A caller that fills the whole struct gets its values through.
        let full = std::mem::size_of::<LyraOptions>() as u32;
        let mut sample = options();
        sample.font_px = 42.0;
        sample.sung = 0x00FF00;
        let base = &sample as *const LyraOptions;
        let px = unsafe { read_appended(base, offsets.font_px, full, 0.0f32) };
        assert_eq!(px, 42.0);
        let sung = unsafe { read_appended(base, offsets.sung, full, 0u32) };
        assert_eq!(read_color(sung), Some(0x00FF00));

        // A pointer field reads back through the same guard.
        let missing: *const c_char =
            unsafe { read_appended(base, offsets.art_path, size, std::ptr::null()) };
        assert!(missing.is_null(), "the short struct has no art path");
        let path = std::ffi::CString::new("cover.png").expect("path");
        sample.art_path = path.as_ptr();
        let base = &sample as *const LyraOptions;
        let art: *const c_char =
            unsafe { read_appended(base, offsets.art_path, full, std::ptr::null()) };
        assert_eq!(unsafe { read_string(art) }.as_deref(), Some("cover.png"));
    }

    #[test]
    fn zero_colour_means_default() {
        assert_eq!(read_color(0), None);
        assert_eq!(read_color(0x123456), Some(0x123456));
    }
}
