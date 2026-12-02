//! Spectrum source: the final audio mix, analysed and drawn as bars.
//!
//! libobs hands the mix to `obs_add_raw_audio_callback` on the audio thread, so
//! the callback only copies samples into an analyser that already owns its
//! buffers. The source itself is an ordinary video source: it ticks the
//! analyser once per frame and draws the band levels into the same BGRA canvas
//! the lyric source uploads.

#![allow(unsafe_code)]

use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

use lyra_render::spectrum::Bars;
use lyra_render::Canvas;
use lyra_scene::Color;
use lyra_spectrum::Analyzer;

use crate::obs::*;

const ID: &[u8] = b"lyric_spectrum\0";
const NAME: &[u8] = b"Lyra Spectrum\0";

const KEY_WIDTH: &[u8] = b"width\0";
const KEY_HEIGHT: &[u8] = b"height\0";
const KEY_STYLE: &[u8] = b"style\0";
const KEY_LOW: &[u8] = b"low\0";
const KEY_HIGH: &[u8] = b"high\0";
const KEY_BACKGROUND: &[u8] = b"background\0";
const KEY_SENSITIVITY: &[u8] = b"sensitivity\0";
const KEY_BANDS: &[u8] = b"bands\0";

const DESC_WIDTH: &[u8] = b"Width\0";
const DESC_HEIGHT: &[u8] = b"Height\0";
const DESC_STYLE: &[u8] = b"Style\0";
const DESC_LOW: &[u8] = b"Colour at the low end\0";
const DESC_HIGH: &[u8] = b"Colour at the high end\0";
const DESC_BACKGROUND: &[u8] = b"Draw a dark panel behind the bars\0";
const DESC_SENSITIVITY: &[u8] = b"Sensitivity (percent)\0";
const DESC_BANDS: &[u8] = b"Bands\0";

const EMPTY: &[u8] = b"\0";
const SAMPLE_RATE: f32 = 48_000.0;
const FFT_SIZE: usize = 2048;

static ANALYZER: OnceLock<Mutex<Analyzer>> = OnceLock::new();
static LAST_TICK: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static MAX_SAMPLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

static CONVERSION: AudioConvertInfo = AudioConvertInfo {
    samples_per_sec: SAMPLE_RATE as u32,
    format: AUDIO_FORMAT_FLOAT_PLANAR,
    speakers: SPEAKERS_STEREO,
    allow_clipping: false,
};

fn analyzer() -> &'static Mutex<Analyzer> {
    ANALYZER.get_or_init(|| Mutex::new(Analyzer::new(SAMPLE_RATE, FFT_SIZE, 64)))
}

/// Ask libobs for the final mix.
pub unsafe fn register_audio() {
    obs_add_raw_audio_callback(0, &CONVERSION, audio_callback, std::ptr::null_mut());
}

pub unsafe fn unregister_audio() {
    obs_remove_raw_audio_callback(0, audio_callback, std::ptr::null_mut());
}

/// Runs on the audio thread: copy and return, never block.
unsafe extern "C" fn audio_callback(_param: *mut c_void, _mix: usize, data: *mut AudioData) {
    if data.is_null() {
        return;
    }
    let data = &*data;
    let frames = data.frames as usize;
    if frames == 0 || data.data[0].is_null() || data.data[1].is_null() {
        return;
    }
    let left = std::slice::from_raw_parts(data.data[0] as *const f32, frames);
    let right = std::slice::from_raw_parts(data.data[1] as *const f32, frames);
    static SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SEEN.swap(true, std::sync::atomic::Ordering::Relaxed) {
        let peak = left
            .iter()
            .chain(right.iter())
            .fold(0.0f32, |acc, sample| acc.max(sample.abs()));
        eprintln!("lyra-obs: spectrum audio callback live, {frames} frames, peak sample {peak:.3}");
    }
    let peak = left
        .iter()
        .chain(right.iter())
        .fold(0.0f32, |acc, sample| acc.max(sample.abs()));
    MAX_SAMPLE.fetch_max(peak.to_bits(), std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut analyzer) = analyzer().try_lock() {
        analyzer.push_planar(left, right);
    }
}

/// A static holding function pointers needs an explicit `Sync` promise.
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

pub unsafe fn register() {
    obs_register_source_s(&INFO.0, SOURCE_INFO_SIZE);
}

struct Source {
    inner: Mutex<Inner>,
}

struct Inner {
    width: u32,
    height: u32,
    bands: Vec<f32>,
    history: lyra_render::spectrum::History,
    style: lyra_render::spectrum::Style,
    sensitivity: f32,
    low: Color,
    high: Color,
    background: Option<Color>,
    bgra: Vec<u8>,
    texture: *mut c_void,
    texture_size: (u32, u32),
}

impl Inner {
    fn draw(&mut self) {
        let (width, height) = (self.width.max(1), self.height.max(1));
        let mut canvas = Canvas::new(width, height);
        let options = Bars {
            low: self.low,
            high: self.high,
            background: self.background,
            sensitivity: self.sensitivity,
            style: self.style,
            history: self.history.len().max(1),
        };
        lyra_render::spectrum::draw(&mut canvas, &self.bands, &options, &mut self.history);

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
    }
}

unsafe extern "C" fn source_name(_data: *mut c_void) -> *const c_char {
    NAME.as_ptr() as *const c_char
}

unsafe extern "C" fn source_create(_settings: *mut c_void, source: *mut c_void) -> *mut c_void {
    let _ = source;
    let created = Box::new(Source {
        inner: Mutex::new(Inner {
            width: 1280,
            height: 320,
            bands: vec![0.0; 64],
            history: lyra_render::spectrum::History::new(),
            style: lyra_render::spectrum::Style::Bars,
            sensitivity: 1.0,
            low: Color::rgb(0.19, 0.62, 1.0),
            high: Color::rgb(1.0, 0.36, 0.62),
            background: Some(Color::rgba(0.03, 0.05, 0.09, 0.85)),
            bgra: Vec::new(),
            texture: std::ptr::null_mut(),
            texture_size: (0, 0),
        }),
    });
    Box::into_raw(created) as *mut c_void
}

unsafe extern "C" fn source_destroy(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    let source = Box::from_raw(data as *mut Source);
    let inner = source.inner.lock().unwrap_or_else(|e| e.into_inner());
    if !inner.texture.is_null() {
        obs_enter_graphics();
        gs_texture_destroy(inner.texture);
        obs_leave_graphics();
    }
}

unsafe extern "C" fn source_width(data: *mut c_void) -> u32 {
    lock(data).map(|inner| inner.width).unwrap_or(0)
}

unsafe extern "C" fn source_height(data: *mut c_void) -> u32 {
    lock(data).map(|inner| inner.height).unwrap_or(0)
}

unsafe fn lock(data: *mut c_void) -> Option<std::sync::MutexGuard<'static, Inner>> {
    let source = (data as *const Source).as_ref()?;
    Some(source.inner.lock().unwrap_or_else(|e| e.into_inner()))
}

unsafe extern "C" fn source_defaults(settings: *mut c_void) {
    obs_data_set_default_int(settings, KEY_WIDTH.as_ptr() as *const c_char, 1280);
    obs_data_set_default_int(settings, KEY_HEIGHT.as_ptr() as *const c_char, 320);
    obs_data_set_default_int(settings, KEY_STYLE.as_ptr() as *const c_char, 0);
    obs_data_set_default_int(settings, KEY_SENSITIVITY.as_ptr() as *const c_char, 100);
    obs_data_set_default_bool(settings, KEY_BACKGROUND.as_ptr() as *const c_char, true);
    obs_data_set_default_string(
        settings,
        KEY_LOW.as_ptr() as *const c_char,
        EMPTY.as_ptr() as *const c_char,
    );
    obs_data_set_default_string(
        settings,
        KEY_HIGH.as_ptr() as *const c_char,
        EMPTY.as_ptr() as *const c_char,
    );
}

unsafe extern "C" fn source_properties(_data: *mut c_void) -> *mut c_void {
    let props = obs_properties_create();
    let _ = obs_properties_add_int(
        props,
        KEY_WIDTH.as_ptr() as *const c_char,
        crate::locale::label("SpectrumWidth", DESC_WIDTH),
        160,
        7680,
        10,
    );
    let _ = obs_properties_add_int(
        props,
        KEY_HEIGHT.as_ptr() as *const c_char,
        crate::locale::label("SpectrumHeight", DESC_HEIGHT),
        40,
        2160,
        10,
    );
    let style = obs_properties_add_list(
        props,
        KEY_STYLE.as_ptr() as *const c_char,
        crate::locale::label("SpectrumStyle", DESC_STYLE),
        OBS_COMBO_TYPE_LIST,
        OBS_COMBO_FORMAT_INT,
    );
    for option in lyra_render::spectrum::Style::ALL {
        let name = crate::locale::string(option.locale_key(), option.label());
        if let Ok(text) = std::ffi::CString::new(name) {
            obs_property_list_add_int(style, text.as_ptr() as *const c_char, option.index());
        }
    }
    let _ = obs_properties_add_int(
        props,
        KEY_SENSITIVITY.as_ptr() as *const c_char,
        crate::locale::label("SpectrumSensitivity", DESC_SENSITIVITY),
        10,
        300,
        5,
    );
    let _ = obs_properties_add_color(
        props,
        KEY_LOW.as_ptr() as *const c_char,
        crate::locale::label("SpectrumLow", DESC_LOW),
    );
    let _ = obs_properties_add_color(
        props,
        KEY_HIGH.as_ptr() as *const c_char,
        crate::locale::label("SpectrumHigh", DESC_HIGH),
    );
    let _ = obs_properties_add_bool(
        props,
        KEY_BACKGROUND.as_ptr() as *const c_char,
        crate::locale::label("SpectrumBackground", DESC_BACKGROUND),
    );
    let _ = obs_properties_add_int(
        props,
        KEY_BANDS.as_ptr() as *const c_char,
        crate::locale::label("SpectrumBands", DESC_BANDS),
        8,
        128,
        1,
    );
    props
}

unsafe extern "C" fn source_update(data: *mut c_void, settings: *mut c_void) {
    let Some(mut inner) = lock(data) else { return };
    inner.width =
        obs_data_get_int(settings, KEY_WIDTH.as_ptr() as *const c_char).clamp(160, 7680) as u32;
    inner.height =
        obs_data_get_int(settings, KEY_HEIGHT.as_ptr() as *const c_char).clamp(40, 2160) as u32;
    inner.style = lyra_render::spectrum::Style::from_index(obs_data_get_int(
        settings,
        KEY_STYLE.as_ptr() as *const c_char,
    ));
    inner.sensitivity =
        obs_data_get_int(settings, KEY_SENSITIVITY.as_ptr() as *const c_char) as f32 / 100.0;
    inner.low = crate::color::from_bgr(obs_data_get_int(
        settings,
        KEY_LOW.as_ptr() as *const c_char,
    ));
    inner.high = crate::color::from_bgr(obs_data_get_int(
        settings,
        KEY_HIGH.as_ptr() as *const c_char,
    ));
    inner.background = if obs_data_get_bool(settings, KEY_BACKGROUND.as_ptr() as *const c_char) {
        Some(Color::rgba(0.03, 0.05, 0.09, 0.85))
    } else {
        None
    };
    let bands =
        obs_data_get_int(settings, KEY_BANDS.as_ptr() as *const c_char).clamp(8, 128) as usize;
    if inner.bands.len() != bands {
        inner.bands = vec![0.0; bands];
    }
}

unsafe extern "C" fn source_tick(data: *mut c_void, _seconds: f32) {
    // One analyser serves every instance, so tick it at most once per frame.
    let mut last = LAST_TICK.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    if let Some(previous) = *last {
        if now.duration_since(previous).as_millis() < 8 {
            return;
        }
    }
    *last = Some(now);
    drop(last);

    let Ok(mut analyzer) = analyzer().try_lock() else {
        return;
    };
    analyzer.tick();
    let levels = analyzer.bands().to_vec();
    drop(analyzer);

    if std::env::var_os("LYRA_SPECTRUM_DEBUG").is_some() {
        static TICKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 120 == 0 {
            let peak = levels.iter().copied().fold(0.0f32, f32::max);
            let loudest = levels
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
                .map(|(i, _)| i)
                .unwrap_or(0);
            let loudest_sample =
                f32::from_bits(MAX_SAMPLE.swap(0, std::sync::atomic::Ordering::Relaxed));
            eprintln!(
                "lyra-obs: spectrum peak {peak:.2} at band {loudest} of {}, loudest sample {loudest_sample:.3}",
                levels.len()
            );
        }
    }

    if let Some(mut inner) = lock(data) {
        for (band, level) in inner.bands.iter_mut().zip(levels.iter()) {
            *band = *level;
        }
    }
}

unsafe extern "C" fn source_render(data: *mut c_void, effect: *mut c_void) {
    let Some(mut inner) = lock(data) else { return };
    let (width, height) = (inner.width.max(1), inner.height.max(1));
    if width == 0 || height == 0 {
        return;
    }

    inner.draw();
    if inner.texture.is_null() || inner.texture_size != (width, height) {
        if !inner.texture.is_null() {
            gs_texture_destroy(inner.texture);
        }
        inner.texture = gs_texture_create(width, height, GS_BGRA, 1, std::ptr::null(), GS_DYNAMIC);
        inner.texture_size = (width, height);
    }
    if inner.texture.is_null() {
        return;
    }
    gs_texture_set_image(inner.texture, inner.bgra.as_ptr(), width * 4, false);

    if inner.texture.is_null() {
        return;
    }
    // `obs_source_draw` binds the effect and its vertex shader; `gs_draw_sprite`
    // on its own draws with no shader bound.
    let _ = effect;
    obs_source_draw(inner.texture, 0, 0, width, height, false);
}
