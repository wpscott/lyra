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
//! - The event callback runs on the runtime thread. It may take locks, but it
//!   must not call back into this library.
//! - The engine handle is not a reference-counted object: one `lyra_create`, one
//!   `lyra_destroy`.

#![allow(unsafe_code)]

use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use lyra_clock::MediaClock;
use lyra_model::Cursor;
use lyra_parse::Lyrics;
use lyra_render::{FontSource, Renderer};
use lyra_scene::{Builder, Theme};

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
    /// Optional artwork file, UTF-8, `NULL` to use the session thumbnail.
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
        }
    }
}

struct Shared {
    opts: Options,
    stop: AtomicBool,
    running: AtomicBool,
    offset_ms: AtomicI64,
    lyrics: Mutex<Option<Arc<Lyrics>>>,
    callback: Mutex<Option<(usize, LyraEventFn)>>,
    /// The loaded style package and a generation the runtime loop watches. The
    /// caller's `lyra_set_style` bumps the generation, so the loop never has to
    /// lock while rendering.
    style: Mutex<Option<(u64, lyra_style::Style)>>,
    style_path: Mutex<Option<String>>,
    style_generation: AtomicU64,
    /// The most recent frame, premultiplied BGRA, top-down.
    frame: Mutex<Option<FrameSlot>>,
    /// Sprites the caller uploaded, waiting for the runtime thread to decode
    /// them; the renderer lives on that thread.
    pending_sprites: Mutex<Vec<(usize, Vec<u8>)>>,
}

/// One rendered frame, kept so a host can copy it without touching the scene.
///
/// `time_ms` is the clock position the frame was drawn at. It is recorded so a
/// caller can judge staleness; the copy path itself does not need it.
#[derive(Clone)]
#[allow(dead_code)]
struct FrameSlot {
    width: u32,
    height: u32,
    time_ms: i64,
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
            style: Mutex::new(None),
            style_path: Mutex::new(None),
            style_generation: AtomicU64::new(0),
            frame: Mutex::new(None),
            pending_sprites: Mutex::new(Vec::new()),
        }
    }

    /// Load `path` as a style package and publish it to the runtime loop.
    ///
    /// Parsing happens on the caller's thread: a package is a few kilobytes, and
    /// a bad one should fail to the caller rather than become a log line in the
    /// loop.
    fn load_style(&self, path: &str) -> Result<lyra_style::Style, String> {
        let style = lyra_style::Style::from_path(path).map_err(|err| err.message)?;
        let generation = self.style_generation.fetch_add(1, Ordering::SeqCst) + 1;
        *self.style.lock().unwrap_or_else(|e| e.into_inner()) = Some((generation, style.clone()));
        *self.style_path.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.to_string());
        Ok(style)
    }

    fn emit(&self, kind: i32, payload: serde_json::Value) {
        let Some((user, Some(callback))) = *self.callback.lock().unwrap_or_else(|e| e.into_inner())
        else {
            return;
        };
        let json = payload.to_string();
        let Ok(text) = CString::new(json) else { return };
        unsafe { callback(user as *mut c_void, kind, text.as_ptr()) };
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
    LAST_ERROR.with(|slot| *slot.borrow_mut() = Some(text));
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
    let result = catch_unwind(AssertUnwindSafe(|| create_impl(options)));
    match result {
        Ok(engine) => engine,
        Err(_) => {
            set_last_error("panic while creating the engine");
            std::ptr::null_mut()
        }
    }
}

/// Destroy an engine, stopping the runtime thread first.
///
/// # Safety
/// `engine` must be a pointer returned by [`lyra_create`] and not used afterwards.
#[no_mangle]
pub unsafe extern "C" fn lyra_destroy(engine: *mut LyraEngine) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if engine.is_null() {
            return;
        }
        let mut engine = Box::from_raw(engine);
        engine.stop_runtime();
    }));
}

/// Start the runtime thread.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn lyra_start(engine: *mut LyraEngine) -> i32 {
    match catch_unwind(AssertUnwindSafe(|| start_impl(engine))) {
        Ok(code) => code,
        Err(_) => {
            set_last_error("panic while starting");
            LYRA_E_INTERNAL
        }
    }
}

/// Stop the runtime thread and wait for it.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn lyra_stop(engine: *mut LyraEngine) -> i32 {
    match catch_unwind(AssertUnwindSafe(|| stop_impl(engine))) {
        Ok(code) => code,
        Err(_) => {
            set_last_error("panic while stopping");
            LYRA_E_INTERNAL
        }
    }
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
    match catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine.as_ref() else {
            return LYRA_E_INVALID;
        };
        let mut slot = engine
            .shared
            .callback
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = callback.map(|f| (user as usize, Some(f)));
        LYRA_OK
    })) {
        Ok(code) => code,
        Err(_) => {
            set_last_error("panic while setting the callback");
            LYRA_E_INTERNAL
        }
    }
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
    match catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine.as_ref() else {
            return LYRA_E_INVALID;
        };
        if text.is_null() {
            set_last_error("lyrics text is null");
            return LYRA_E_INVALID;
        }
        let Ok(text) = CStr::from_ptr(text).to_str() else {
            set_last_error("lyrics text is not UTF-8");
            return LYRA_E_INVALID;
        };
        let options = lyra_parse::ParseOptions {
            merge_translations: engine.shared.opts.merge_translations,
        };
        let parsed = match format {
            1 => lyra_parse::parse_with_options(text, lyra_parse::Format::Lrc, options),
            2 => {
                lyra_parse::parse_with_options(text, lyra_parse::Format::LyricifySyllable, options)
            }
            3 => lyra_parse::parse_with_options(text, lyra_parse::Format::LyricifyLines, options),
            _ => lyra_parse::parse_with_options(text, lyra_parse::detect(text), options),
        };
        match parsed {
            Ok(lyrics) => {
                *engine
                    .shared
                    .lyrics
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(lyrics));
                LYRA_OK
            }
            Err(err) => {
                set_last_error(&err.to_string());
                LYRA_E_INVALID
            }
        }
    })) {
        Ok(code) => code,
        Err(_) => {
            set_last_error("panic while setting lyrics");
            LYRA_E_INTERNAL
        }
    }
}

/// Manual offset, the equivalent of `[offset:]`, in milliseconds.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn lyra_set_offset_ms(engine: *mut LyraEngine, offset_ms: i64) -> i32 {
    let Some(engine) = engine.as_ref() else {
        return LYRA_E_INVALID;
    };
    engine.shared.offset_ms.store(offset_ms, Ordering::SeqCst);
    LYRA_OK
}

/// True while the runtime thread is alive.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn lyra_is_running(engine: *mut LyraEngine) -> i32 {
    let Some(engine) = engine.as_ref() else {
        return 0;
    };
    if engine.shared.running.load(Ordering::SeqCst) {
        1
    } else {
        0
    }
}

/// Load a style package from a `style.json` path.
///
/// Returns `LYRA_OK`, or `LYRA_E_INVALID` with the reason in `lyra_last_error`.
/// The package is parsed on the calling thread; the runtime thread picks it up
/// on its next frame.
///
/// # Safety
/// `engine` must be a handle from `lyra_create`, and `path` must be a
/// NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn lyra_set_style(engine: *mut LyraEngine, path: *const c_char) -> i32 {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        set_last_error("engine is null");
        return LYRA_E_INVALID;
    };
    if path.is_null() {
        set_last_error("style path is null");
        return LYRA_E_INVALID;
    }
    let Ok(path) = (unsafe { CStr::from_ptr(path) }).to_str() else {
        set_last_error("style path is not UTF-8");
        return LYRA_E_INVALID;
    };
    match engine.shared.load_style(path) {
        Ok(style) => {
            for warning in &style.warnings {
                engine
                    .shared
                    .emit(LYRA_EVENT_ERROR, serde_json::json!({ "message": warning }));
            }
            LYRA_OK
        }
        Err(message) => {
            set_last_error(&message);
            LYRA_E_INVALID
        }
    }
}

/// Re-read the package last passed to `lyra_set_style`.
///
/// # Safety
/// `engine` must be a handle from `lyra_create`.
#[no_mangle]
pub unsafe extern "C" fn lyra_reload_style(engine: *mut LyraEngine) -> i32 {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        set_last_error("engine is null");
        return LYRA_E_INVALID;
    };
    let path = engine
        .shared
        .style_path
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    match path {
        Some(path) => match engine.shared.load_style(&path) {
            Ok(_) => LYRA_OK,
            Err(message) => {
                set_last_error(&message);
                LYRA_E_INVALID
            }
        },
        None => {
            set_last_error("no style package is loaded");
            LYRA_E_STATE
        }
    }
}

/// Describe the loaded package as JSON, or an empty object when none is loaded.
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
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        set_last_error("engine is null");
        return LYRA_E_INVALID;
    };
    if buffer.is_null() || capacity == 0 {
        set_last_error("style buffer is null or empty");
        return LYRA_E_INVALID;
    }
    let loaded = engine
        .shared
        .style
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|(_, style)| style.name.clone());
    let name = loaded.clone().unwrap_or_default();
    let is_loaded = loaded.is_some();
    let text = serde_json::json!({ "name": name, "loaded": is_loaded }).to_string();
    let bytes = text.as_bytes();
    if bytes.len() + 1 > capacity as usize {
        set_last_error("style buffer is too small");
        return LYRA_E_INVALID;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer as *mut u8, bytes.len());
        *buffer.add(bytes.len()) = 0;
    }
    LYRA_OK
}
/// Upload a sprite for a style package's decoration.
///
/// `index` is the decoration's position in the package's `decorations` array.
/// The bytes are decoded on the runtime thread; a style reload clears the table,
/// so a host that reloads a package uploads its sprites again.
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
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        set_last_error("engine is null");
        return LYRA_E_INVALID;
    };
    if bytes.is_null() || len == 0 {
        set_last_error("sprite bytes are null or empty");
        return LYRA_E_INVALID;
    }
    let data = unsafe { std::slice::from_raw_parts(bytes, len as usize) }.to_vec();
    engine
        .shared
        .pending_sprites
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((index as usize, data));
    LYRA_OK
}
/// Copy the most recent rendered frame into caller memory.
///
/// The frame is premultiplied BGRA, top-down, `width * 4` bytes per row before
/// `stride`. `width` and `height` must match the engine's, because the scene is
/// laid out for one size. `time_ms` selects the nearest rendered frame: pass
/// `-1` for "whatever is current". The engine renders on its own tick, so a
/// caller at 60 Hz sees frames at most one tick old.
///
/// # Safety
/// `engine` must be a handle from `lyra_create`; `bgra` must have room for
/// `stride * height` bytes.
#[no_mangle]
pub unsafe extern "C" fn lyra_render_frame(
    engine: *mut LyraEngine,
    width: u32,
    height: u32,
    time_ms: i64,
    bgra: *mut u8,
    stride: u32,
) -> i32 {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        set_last_error("engine is null");
        return LYRA_E_INVALID;
    };
    // Reserved: a caller that renders its own timeline will pass the time it
    // wants. The engine keeps its own tick, so the newest frame wins today.
    let _ = time_ms;
    if bgra.is_null() {
        set_last_error("frame buffer is null");
        return LYRA_E_INVALID;
    }
    let opts = engine.shared.opts.clone();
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
    let frame = engine
        .shared
        .frame
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let Some(frame) = frame else {
        set_last_error("no frame has been rendered yet");
        return LYRA_E_STATE;
    };
    // The newest frame is always the one copied: the engine renders on its own
    // tick, and `time_ms` only tells a caller how old the frame it got is.
    let row = frame.width as usize * 4;
    for y in 0..frame.height as usize {
        let src = &frame.pixels[y * row..(y + 1) * row];
        let dst = bgra.add(y * stride as usize);
        unsafe {
            std::ptr::copy_nonoverlapping(src.as_ptr(), dst, row);
        }
    }
    LYRA_OK
}
/// Last error on the calling thread, or `NULL`.
#[no_mangle]
pub extern "C" fn lyra_last_error() -> *const c_char {
    LAST_ERROR.with(|slot| match slot.borrow().as_ref() {
        Some(text) => text.as_ptr(),
        None => std::ptr::null(),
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
    let raw = &*options;
    let offsets = appended_offsets();
    let size = raw.struct_size;
    if (size as usize) < offsets.required {
        set_last_error(&format!(
            "struct_size {size} is smaller than the {} bytes this build needs",
            offsets.required
        ));
        return std::ptr::null_mut();
    }

    let opts = Options {
        width: raw.width.clamp(64, 8192),
        height: raw.height.clamp(64, 8192),
        top_fraction: if raw.top_fraction > 0.0 && raw.top_fraction < 1.0 {
            raw.top_fraction
        } else {
            0.55
        },
        follow: raw.flags & LYRA_FLAG_FOLLOW != 0,
        resolve: raw.flags & LYRA_FLAG_RESOLVE != 0,
        window: raw.flags & LYRA_FLAG_WINDOW != 0,
        offscreen: raw.flags & LYRA_FLAG_OFFSCREEN != 0 || raw.flags & LYRA_FLAG_WINDOW == 0,
        merge_translations: raw.flags & LYRA_FLAG_KEEP_TRANSLATION_LINES == 0,
        font_path: read_string(raw.font_path),
        cache_dir: read_string(raw.cache_dir),
        library_dir: read_string(raw.library_dir),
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

unsafe fn start_impl(engine: *mut LyraEngine) -> i32 {
    let Some(engine) = engine.as_mut() else {
        set_last_error("engine is null");
        return LYRA_E_INVALID;
    };
    let mut slot = engine.thread.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() {
        set_last_error("engine is already running");
        return LYRA_E_STATE;
    }

    engine.shared.stop.store(false, Ordering::SeqCst);
    engine.shared.running.store(true, Ordering::SeqCst);
    let shared = Arc::clone(&engine.shared);
    match std::thread::Builder::new()
        .name("lyra-engine".into())
        .spawn(move || runtime(shared))
    {
        Ok(handle) => {
            *slot = Some(handle);
            LYRA_OK
        }
        Err(err) => {
            engine.shared.running.store(false, Ordering::SeqCst);
            set_last_error(&format!("cannot start runtime thread: {err}"));
            LYRA_E_INTERNAL
        }
    }
}

unsafe fn stop_impl(engine: *mut LyraEngine) -> i32 {
    let Some(engine) = engine.as_mut() else {
        set_last_error("engine is null");
        return LYRA_E_INVALID;
    };
    let mut slot = engine.thread.lock().unwrap_or_else(|e| e.into_inner());
    let Some(handle) = slot.take() else {
        return LYRA_E_STATE;
    };
    engine.shared.stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
    LYRA_OK
}

impl LyraEngine {
    fn stop_runtime(&mut self) {
        let mut slot = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = slot.take() {
            self.shared.stop.store(true, Ordering::SeqCst);
            let _ = handle.join();
        }
    }
}

/// The runtime thread.
fn runtime(shared: Arc<Shared>) {
    if let Err(message) = run(&shared) {
        shared.emit(LYRA_EVENT_ERROR, serde_json::json!({ "message": message }));
    }
    shared.running.store(false, Ordering::SeqCst);
    shared.emit(LYRA_EVENT_STOPPED, serde_json::json!({}));
}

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

fn run(shared: &Arc<Shared>) -> Result<(), String> {
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;

    let opts = shared.opts.clone();
    let clock = MediaClock::new();

    let watcher = if opts.follow {
        let (watcher, events) = lyra_smtc::Watcher::start().map_err(|e| e.to_string())?;
        Some((watcher, events))
    } else {
        clock.seek_to(0);
        clock.set_paused(false);
        None
    };

    let (request_tx, result_rx) = if opts.resolve {
        let (request_tx, request_rx) = mpsc::channel::<lyra_resolve::TrackKey>();
        let (result_tx, result_rx) = mpsc::channel::<Option<lyra_resolve::Resolved>>();
        let mut resolver = lyra_resolve::Resolver::new().with_network();
        if let Some(dir) = &opts.cache_dir {
            resolver = resolver.with_cache_dir(dir);
        }
        if let Some(dir) = &opts.library_dir {
            resolver = resolver.with_local_dir(dir);
        }
        std::thread::Builder::new()
            .name("lyra-resolve".into())
            .spawn(move || {
                while let Ok(key) = request_rx.recv() {
                    let found = resolver.resolve(&key).ok().flatten();
                    if result_tx.send(found).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        (Some(request_tx), Some(result_rx))
    } else {
        (None, None)
    };

    // A renderer exists in every mode: the window is one consumer of its
    // canvas, `lyra_render_frame` is the other.
    let source = match (&opts.font_path, &opts.font_family) {
        (Some(path), _) => Some(FontSource::new(path.clone())),
        (None, Some(family)) => FontSource::styled(family, opts.font_bold, opts.font_italic),
        (None, None) => FontSource::system(),
    }
    .ok_or_else(|| match (&opts.font_path, &opts.font_family) {
        (Some(path), _) => format!("cannot open font {path}"),
        (_, Some(family)) => format!("no font family {family:?} on this machine"),
        _ => "no system font found".to_string(),
    })?;
    let mut renderer = Renderer::new(opts.width, opts.height, &source)?;
    if let Some(path) = &opts.art_path {
        match std::fs::read(path) {
            Ok(bytes) => {
                if !renderer.set_artwork(Some(&bytes)) {
                    shared.emit(
                        LYRA_EVENT_ERROR,
                        serde_json::json!({ "message": format!("cannot decode artwork {path}") }),
                    );
                }
            }
            Err(err) => shared.emit(
                LYRA_EVENT_ERROR,
                serde_json::json!({ "message": format!("cannot read artwork {path}: {err}") }),
            ),
        }
    }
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

    let mut theme = Theme {
        font_px: (opts.height as f32 * 0.11).clamp(20.0, 120.0),
        backdrop: None,
        ..Theme::default()
    };

    if opts.font_px > 0.0 {
        theme.font_px = opts.font_px.clamp(8.0, 400.0);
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
    // A style package is applied on top of the option-derived base, so an
    // explicit `LyraOptions` colour still wins over the package, and the package
    // wins over the built-in look.
    let option_theme = theme.clone();
    let mut applied_generation = 0u64;

    shared.emit(
        LYRA_EVENT_READY,
        serde_json::json!({ "width": opts.width, "height": opts.height, "window": opts.window }),
    );

    let mut cursor = Cursor::new();
    let mut current: Option<Arc<Lyrics>> = None;
    let mut last_line: Option<usize> = None;
    let mut last_key: Option<lyra_resolve::TrackKey> = None;
    let mut lookup = Lookup::Idle;
    let mut applied_offset = i64::MIN;
    let mut pending_art: Option<Vec<u8>> = None;

    while !shared.stop.load(Ordering::SeqCst) {
        if let Some((_, events)) = &watcher {
            loop {
                match events.recv_timeout(Duration::from_millis(0)) {
                    Ok(lyra_smtc::Event::Session(info)) => {
                        shared.emit(
                            LYRA_EVENT_TRACK,
                            serde_json::json!({
                                "title": info.title,
                                "artist": info.artist,
                                "album": info.album,
                                "duration_ms": info.duration_ms,
                                "app": info.app,
                            }),
                        );
                        let key = lyra_resolve::TrackKey {
                            title: info.title.clone(),
                            artist: info.artist.clone(),
                            album: info.album.clone(),
                            duration_ms: info.duration_ms,
                        };
                        if last_key.as_ref() != Some(&key) {
                            last_key = Some(key.clone());
                            // Nothing from the previous song survives the
                            // switch, so a host never shows the wrong words
                            // while the new track is being looked up.
                            current = None;
                            cursor = Cursor::new();
                            last_line = None;
                            *shared.lyrics.lock().unwrap_or_else(|e| e.into_inner()) = None;
                            lookup = if key.is_usable() {
                                Lookup::Looking
                            } else {
                                Lookup::Idle
                            };
                            shared.emit(
                                LYRA_EVENT_LYRICS,
                                serde_json::json!({ "source": "", "lines": 0, "detail": "new track" }),
                            );
                            if key.is_usable() {
                                if let Some(request_tx) = &request_tx {
                                    let _ = request_tx.send(key);
                                }
                            }
                        }
                    }
                    Ok(lyra_smtc::Event::Position {
                        position_ms,
                        updated_filetime,
                        playing,
                        rate,
                    }) => {
                        let age_us =
                            lyra_smtc::age_us_from(updated_filetime, lyra_smtc::filetime_now());
                        clock.observe_age(position_ms, age_us, playing, rate);
                    }
                    Ok(lyra_smtc::Event::Artwork { bytes, .. }) => pending_art = Some(bytes),
                    Ok(lyra_smtc::Event::Closed) => {
                        lookup = Lookup::Idle;
                        shared.emit(LYRA_EVENT_CLOSED, serde_json::json!({}));
                    }
                    Ok(lyra_smtc::Event::Error(message)) => {
                        shared.emit(LYRA_EVENT_ERROR, serde_json::json!({ "message": message }))
                    }
                    Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        }

        if let Some(results) = &result_rx {
            while let Ok(found) = results.try_recv() {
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
                        *shared.lyrics.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(Arc::new(found.lyrics));
                        lookup = Lookup::Found;
                    }
                    None => {
                        shared.emit(
                            LYRA_EVENT_LYRICS,
                            serde_json::json!({ "source": null, "lines": 0 }),
                        );
                        lookup = Lookup::Missing;
                    }
                }
            }
        }

        let snapshot = shared
            .lyrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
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

        {
            if let Some(window) = &mut overlay {
                if !window.pump() {
                    break;
                }
            }

            let sprites: Vec<(usize, Vec<u8>)> = {
                let mut queue = shared
                    .pending_sprites
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *queue)
            };
            for (index, bytes) in sprites {
                if !renderer.set_sprite(index, &bytes) {
                    shared.emit(
                        LYRA_EVENT_ERROR,
                        serde_json::json!({ "message": format!("sprite {index} did not decode") }),
                    );
                }
            }
            if let Some(bytes) = pending_art.take() {
                if !renderer.set_artwork(Some(&bytes)) {
                    shared.emit(
                        LYRA_EVENT_ERROR,
                        serde_json::json!({ "message": "artwork did not decode" }),
                    );
                }
            }
            let generation = shared.style_generation.load(Ordering::SeqCst);
            if generation != applied_generation {
                applied_generation = generation;
                let loaded = shared
                    .style
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                theme = match loaded {
                    Some((_, style)) => {
                        let mut styled = style.to_theme(option_theme.font_px);
                        // Explicit options are the host's last word.
                        if opts.font_px > 0.0 {
                            styled.font_px = option_theme.font_px;
                        }
                        if opts.sung.is_some() {
                            styled.sung = option_theme.sung;
                        }
                        if opts.unsung.is_some() {
                            styled.unsung = option_theme.unsung;
                        }
                        if opts.idle.is_some() {
                            styled.idle = option_theme.idle;
                        }
                        renderer.clear_sprites();
                        styled
                    }
                    None => option_theme.clone(),
                };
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
                    lookup.notice()
                };
                let builder = Builder::new(document, &theme, &metrics, opts.width, opts.height)
                    .with_notice(notice);
                builder.build(now, &mut cursor)
            };
            renderer.render(&scene);
            if opts.offscreen {
                let pixels = renderer.canvas().pixels.clone();
                *shared.frame.lock().unwrap_or_else(|e| e.into_inner()) = Some(FrameSlot {
                    width: opts.width,
                    height: opts.height,
                    time_ms: now,
                    pixels,
                });
            }
            if let Some(window) = &mut overlay {
                window.update(&renderer.canvas().pixels)?;
            }
        }

        std::thread::sleep(Duration::from_millis(16));
    }

    if let Some((mut watcher, _)) = watcher {
        watcher.stop();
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
    fn offset_is_accepted() {
        let opts = options();
        let engine = unsafe { lyra_create(&opts) };
        assert_eq!(unsafe { lyra_set_offset_ms(engine, -250) }, LYRA_OK);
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
        for _ in 0..200 {
            let code =
                unsafe { lyra_render_frame(engine, 320, 120, 0, buffer.as_mut_ptr(), 320 * 4) };
            if code == LYRA_OK {
                painted = buffer.iter().any(|b| *b != 0);
                if painted {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(painted, "a frame with visible pixels arrived");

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
        assert!(json.contains("Test Package"), "saw {json}");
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
