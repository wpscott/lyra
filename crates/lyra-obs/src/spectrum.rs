//! Spectrum source: the final audio mix, analysed and drawn as bars.
//!
//! libobs hands the mix to `obs_add_raw_audio_callback` on the audio thread, so
//! the callback only copies samples into a buffer that has room for them. The
//! source itself is an ordinary video source: its tick takes the samples to the
//! analyser and draws the band levels into the same BGRA canvas the lyric source
//! uploads.

#![allow(unsafe_code)]

use std::ffi::{c_char, c_void};
use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use lyra_render::spectrum::Bars;
use lyra_render::Canvas;
use lyra_scene::{Cmd, Color, Rect, Scene};
use lyra_spectrum::Analyzer;

use crate::log::{self, guarded};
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

const DEFAULT_BANDS: i64 = 64;
/// OBS stores colours as 0xBBGGRR: a blue at the low end, a pink at the high one.
const DEFAULT_LOW: i64 = 0xFF_9E_30;
const DEFAULT_HIGH: i64 = 0x9E_5C_FF;

const SAMPLE_RATE: f32 = 48_000.0;
const FFT_SIZE: usize = 2048;

/// The newest samples of the mix, on their way from the audio thread to a tick.
///
/// Either side holds it for a moment only, to copy a block in or to swap it for an
/// empty one. So the audio thread does not wait for an analysis, and loses no block
/// to one either: a gap in the sound lights up every bar, like a click.
static INBOX: Mutex<Vec<f32>> = Mutex::new(Vec::new());

static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();

/// There is one mix, so one analyser serves every source.
struct Shared {
    analyzer: Analyzer,
    /// What the last tick found in the inbox.
    samples: Vec<f32>,
    ticked: Option<Instant>,
    /// When [`Shared::report`] wrote its last line, and the loudest sample since.
    reported: Option<Instant>,
    loudest: f32,
}

static CONVERSION: AudioConvertInfo = AudioConvertInfo {
    samples_per_sec: SAMPLE_RATE as u32,
    format: AUDIO_FORMAT_FLOAT_PLANAR,
    speakers: SPEAKERS_STEREO,
    allow_clipping: false,
};

impl Shared {
    fn lock() -> MutexGuard<'static, Shared> {
        let shared = SHARED.get_or_init(|| {
            Mutex::new(Shared {
                analyzer: Analyzer::new(SAMPLE_RATE, FFT_SIZE, 64),
                samples: Vec::with_capacity(FFT_SIZE),
                ticked: None,
                reported: None,
                loudest: 0.0,
            })
        });
        shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The levels at `now`. The sources that ask after the first in a frame get the
    /// same ones.
    fn levels(&mut self, now: Instant) -> Vec<f32> {
        self.samples.clear();
        let mut inbox = INBOX.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::swap(&mut self.samples, &mut *inbox);
        drop(inbox);
        self.analyzer.push(&self.samples, 1);

        let elapsed = self.ticked.map(|at| now.saturating_duration_since(at));
        self.ticked = Some(now);
        self.analyzer.tick(elapsed.unwrap_or_default());
        self.report(now);
        self.analyzer.bands().to_vec()
    }

    /// With `LYRA_SPECTRUM_DEBUG`, say twice a second what OBS delivers and what
    /// the analyser makes of it: for a spectrum that does not move.
    fn report(&mut self, now: Instant) {
        static WANTED: OnceLock<bool> = OnceLock::new();
        if !WANTED.get_or_init(|| std::env::var_os("LYRA_SPECTRUM_DEBUG").is_some()) {
            return;
        }
        let samples = self.samples.iter();
        self.loudest = samples.fold(self.loudest, |peak, sample| peak.max(sample.abs()));
        let age = self.reported.map(|at| now.saturating_duration_since(at));
        if age.map_or(false, |age| age < Duration::from_millis(500)) {
            return;
        }
        self.reported = Some(now);
        let bands = self.analyzer.bands();
        let band = (0..bands.len()).max_by(|a, b| bands[*a].total_cmp(&bands[*b]));
        log::info(&format!(
            "spectrum peak {:.2} at band {} of {}, loudest sample {:.3}",
            self.analyzer.peak(),
            band.unwrap_or(0),
            bands.len(),
            std::mem::take(&mut self.loudest)
        ));
    }
}

/// A decoration in the lyric source. It keeps the scene's placement and layer,
/// and replaces the preview image with mirrored LED columns that render the
/// same mix as the standalone spectrum source.
pub(crate) struct Meter {
    image: usize,
    colors: Vec<Color>,
    bands: Vec<f32>,
}

impl Meter {
    pub(crate) fn from_style(style: &lyra_style::Style) -> Vec<Self> {
        style
            .decorations
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.spectrum.is_empty())
            .map(|(image, d)| Self {
                image,
                colors: d.spectrum.clone(),
                bands: vec![0.0; d.spectrum.len()],
            })
            .collect()
    }

    pub(crate) fn tick(meters: &mut [Self], now: Instant) -> lyra_scene::AudioLevels {
        let mut mix = Shared::lock();
        let levels = mix.levels(now);
        let d = mix.analyzer.dynamics();
        drop(mix);
        for meter in meters {
            meter.bands = lyra_spectrum::resample(&levels, meter.colors.len());
        }
        lyra_scene::AudioLevels {
            bass: d.bass,
            mid: d.mid,
            treble: d.treble,
            beat: d.beat,
        }
    }

    pub(crate) fn draw(&self, scene: &mut Scene) {
        let Some((index, rect, opacity)) =
            scene
                .cmds
                .iter()
                .enumerate()
                .find_map(|(i, cmd)| match *cmd {
                    Cmd::Sprite {
                        image,
                        rect,
                        opacity,
                        ..
                    } if image == self.image => Some((i, rect, opacity)),
                    _ => None,
                })
        else {
            return;
        };

        // Snap both edges independently so the gaps survive downscaling.
        let column = rect.w / self.bands.len() as f32;
        let rows = ((rect.h / 6.0).floor() as i32).clamp(1, 37);
        let pitch = rect.h / (2 * rows + 1) as f32;
        let mid = rect.y + rect.h * 0.5;
        let blocks = self.bands.iter().enumerate().flat_map(|(i, &level)| {
            let x = rect.x + i as f32 * column;
            let width = ((x + column * 0.75).round() - x.round()).max(1.0);
            let color = self.colors[i].with_alpha(self.colors[i].a * opacity);
            // One row stays lit at rest, like the baseline of a hardware meter.
            let lit = (level * rows as f32).round() as i32;
            (-lit..=lit).map(move |row| {
                let y = mid + row as f32 * pitch;
                let top = (y - pitch * 0.35).round();
                let height = ((y + pitch * 0.35).round() - top).max(1.0);
                Cmd::Rect {
                    rect: Rect::new(x.round(), top, width, height),
                    color,
                }
            })
        });
        scene.cmds.splice(index..=index, blocks);
    }
}

/// Ask libobs for the final mix.
pub unsafe fn register_audio() {
    let mut inbox = INBOX.lock().unwrap_or_else(|e| e.into_inner());
    inbox.reserve_exact(FFT_SIZE);
    drop(inbox);
    obs_add_raw_audio_callback(0, &CONVERSION, audio_callback, std::ptr::null_mut());
}

pub unsafe fn unregister_audio() {
    obs_remove_raw_audio_callback(0, audio_callback, std::ptr::null_mut());
}

/// Runs on the audio thread: copy and return, never block.
unsafe extern "C" fn audio_callback(_param: *mut c_void, _mix: usize, data: *mut AudioData) {
    guarded("taking the mix", (), || {
        let Some(data) = data.as_ref() else { return };
        let frames = data.frames as usize;
        if frames == 0 || data.data[0].is_null() || data.data[1].is_null() {
            return;
        }
        let left = std::slice::from_raw_parts(data.data[0] as *const f32, frames);
        let right = std::slice::from_raw_parts(data.data[1] as *const f32, frames);
        let mut inbox = match INBOX.try_lock() {
            Ok(inbox) => inbox,
            Err(TryLockError::Poisoned(inbox)) => inbox.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        // More than one window is never looked at, so the oldest samples go when no
        // source takes them.
        let start = frames.saturating_sub(FFT_SIZE);
        let excess = (inbox.len() + frames - start).saturating_sub(FFT_SIZE);
        inbox.drain(..excess);
        let mono = left[start..].iter().zip(&right[start..]);
        inbox.extend(mono.map(|(left, right)| (left + right) * 0.5));
    });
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
    /// The level of each bar, as many as the settings ask for.
    bands: Vec<f32>,
    /// Set by a tick, cleared once its levels are drawn.
    fresh: bool,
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
    fn new() -> Self {
        Self {
            width: 1280,
            height: 320,
            bands: vec![0.0; DEFAULT_BANDS as usize],
            fresh: false,
            history: lyra_render::spectrum::History::new(),
            style: lyra_render::spectrum::Style::Bars,
            sensitivity: 1.0,
            low: crate::color::from_bgr(DEFAULT_LOW),
            high: crate::color::from_bgr(DEFAULT_HIGH),
            background: Some(Color::rgba(0.03, 0.05, 0.09, 0.85)),
            bgra: Vec::new(),
            texture: std::ptr::null_mut(),
            texture_size: (0, 0),
        }
    }

    unsafe fn apply_settings(&mut self, settings: *mut c_void) {
        if settings.is_null() {
            return;
        }
        self.width =
            obs_data_get_int(settings, KEY_WIDTH.as_ptr() as *const c_char).clamp(160, 7680) as u32;
        self.height =
            obs_data_get_int(settings, KEY_HEIGHT.as_ptr() as *const c_char).clamp(40, 2160) as u32;
        self.style = lyra_render::spectrum::Style::from_index(obs_data_get_int(
            settings,
            KEY_STYLE.as_ptr() as *const c_char,
        ));
        self.sensitivity =
            obs_data_get_int(settings, KEY_SENSITIVITY.as_ptr() as *const c_char) as f32 / 100.0;
        self.low = crate::color::from_bgr(obs_data_get_int(
            settings,
            KEY_LOW.as_ptr() as *const c_char,
        ));
        self.high = crate::color::from_bgr(obs_data_get_int(
            settings,
            KEY_HIGH.as_ptr() as *const c_char,
        ));
        self.background = if obs_data_get_bool(settings, KEY_BACKGROUND.as_ptr() as *const c_char) {
            Some(Color::rgba(0.03, 0.05, 0.09, 0.85))
        } else {
            None
        };
        let bands =
            obs_data_get_int(settings, KEY_BANDS.as_ptr() as *const c_char).clamp(8, 128) as usize;
        if self.bands.len() != bands {
            self.bands = vec![0.0; bands];
            // Its rows have the old number of bars.
            self.history = lyra_render::spectrum::History::new();
        }
    }

    fn draw(&mut self) {
        let mut canvas = Canvas::new(self.width, self.height);
        let options = Bars {
            low: self.low,
            high: self.high,
            background: self.background,
            sensitivity: self.sensitivity,
            style: self.style,
            ..Bars::default()
        };
        lyra_render::spectrum::draw(&mut canvas, &self.bands, &options, &mut self.history);
        canvas.write_straight_bgra(&mut self.bgra);
    }
}

unsafe extern "C" fn source_name(_data: *mut c_void) -> *const c_char {
    crate::locale::label("SpectrumName", NAME)
}

unsafe extern "C" fn source_create(settings: *mut c_void, _source: *mut c_void) -> *mut c_void {
    guarded("creating the spectrum", std::ptr::null_mut(), || {
        // libobs hands over the saved settings here and does not call `update` after.
        let mut inner = Inner::new();
        inner.apply_settings(settings);
        let created = Box::new(Source {
            inner: Mutex::new(inner),
        });
        Box::into_raw(created) as *mut c_void
    })
}

unsafe extern "C" fn source_destroy(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    guarded("removing the spectrum", (), || {
        let source = Box::from_raw(data as *mut Source);
        let inner = source.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.texture.is_null() {
            obs_enter_graphics();
            gs_texture_destroy(inner.texture);
            obs_leave_graphics();
        }
    });
}

unsafe extern "C" fn source_width(data: *mut c_void) -> u32 {
    guarded("measuring the spectrum", 0, || {
        lock(data).map_or(0, |inner| inner.width)
    })
}

unsafe extern "C" fn source_height(data: *mut c_void) -> u32 {
    guarded("measuring the spectrum", 0, || {
        lock(data).map_or(0, |inner| inner.height)
    })
}

unsafe fn lock(data: *mut c_void) -> Option<MutexGuard<'static, Inner>> {
    let source = (data as *const Source).as_ref()?;
    Some(source.inner.lock().unwrap_or_else(|e| e.into_inner()))
}

unsafe extern "C" fn source_defaults(settings: *mut c_void) {
    guarded("setting the defaults", (), || set_defaults(settings));
}

unsafe fn set_defaults(settings: *mut c_void) {
    obs_data_set_default_int(settings, KEY_WIDTH.as_ptr() as *const c_char, 1280);
    obs_data_set_default_int(settings, KEY_HEIGHT.as_ptr() as *const c_char, 320);
    obs_data_set_default_int(settings, KEY_STYLE.as_ptr() as *const c_char, 0);
    obs_data_set_default_int(settings, KEY_SENSITIVITY.as_ptr() as *const c_char, 100);
    obs_data_set_default_bool(settings, KEY_BACKGROUND.as_ptr() as *const c_char, true);
    obs_data_set_default_int(settings, KEY_LOW.as_ptr() as *const c_char, DEFAULT_LOW);
    obs_data_set_default_int(settings, KEY_HIGH.as_ptr() as *const c_char, DEFAULT_HIGH);
    obs_data_set_default_int(settings, KEY_BANDS.as_ptr() as *const c_char, DEFAULT_BANDS);
}

unsafe extern "C" fn source_properties(_data: *mut c_void) -> *mut c_void {
    guarded("building the dialog", std::ptr::null_mut(), || properties())
}

unsafe fn properties() -> *mut c_void {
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
    guarded("taking the settings", (), || {
        if let Some(mut inner) = lock(data) {
            inner.apply_settings(settings);
        }
    });
}

unsafe extern "C" fn source_tick(data: *mut c_void, _seconds: f32) {
    guarded("listening", (), || {
        let levels = Shared::lock().levels(Instant::now());
        if let Some(mut inner) = lock(data) {
            inner.bands = lyra_spectrum::resample(&levels, inner.bands.len());
            inner.fresh = true;
        }
    });
}

unsafe extern "C" fn source_render(data: *mut c_void, _effect: *mut c_void) {
    guarded("drawing the spectrum", (), || {
        let Some(mut inner) = lock(data) else { return };
        let (width, height) = (inner.width, inner.height);

        // libobs renders a source once for every display that shows it. Only the
        // first time is a new frame, or the history would run faster with each one.
        if std::mem::take(&mut inner.fresh) {
            inner.draw();
            if inner.texture.is_null() || inner.texture_size != (width, height) {
                if !inner.texture.is_null() {
                    gs_texture_destroy(inner.texture);
                }
                inner.texture =
                    gs_texture_create(width, height, GS_BGRA, 1, std::ptr::null(), GS_DYNAMIC);
                inner.texture_size = (width, height);
            }
            if !inner.texture.is_null() {
                gs_texture_set_image(inner.texture, inner.bgra.as_ptr(), width * 4, false);
            }
        }
        if inner.texture.is_null() {
            return;
        }
        // `obs_source_draw` binds the effect and its vertex shader; `gs_draw_sprite`
        // on its own draws with no shader bound.
        obs_source_draw(inner.texture, 0, 0, width, height, false);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyra_render::spectrum::Style;
    use std::ptr::null_mut;

    /// A source the way OBS makes it from a saved scene: these settings over the
    /// defaults, and no `update` afterwards.
    unsafe fn saved(values: &[(&[u8], i64)]) -> *mut c_void {
        let settings = obs_data_create();
        source_defaults(settings);
        for (key, value) in values {
            obs_data_set_int(settings, key.as_ptr() as *const c_char, *value);
        }
        let source = source_create(settings, null_mut());
        obs_data_release(settings);
        source
    }

    #[test]
    fn a_saved_source_comes_back_with_its_settings() {
        unsafe {
            let source = saved(&[
                (KEY_WIDTH, 640),
                (KEY_HEIGHT, 200),
                (KEY_STYLE, Style::Waterfall.index()),
                (KEY_SENSITIVITY, 150),
                (KEY_LOW, 0x00_00FF),
                (KEY_BANDS, 32),
            ]);
            // Nothing is there to take over where there are no settings.
            source_update(source, null_mut());
            assert_eq!((source_width(source), source_height(source)), (640, 200));
            {
                let inner = lock(source).unwrap();
                assert!(!inner.fresh, "nothing was heard yet");
                assert_eq!(inner.style, Style::Waterfall);
                assert_eq!(inner.sensitivity, 1.5);
                assert_eq!(inner.low, Color::rgb(1.0, 0.0, 0.0));
                assert_eq!(inner.bands.len(), 32);
            }
            source_destroy(source);
        }
    }

    #[test]
    fn an_untouched_source_has_all_its_bars_and_colours() {
        let same = |a: Color, b: Color| {
            let off = [a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a];
            off.iter().all(|off| off.abs() < 0.005)
        };
        unsafe {
            let source = saved(&[]);
            {
                let inner = lock(source).unwrap();
                let intended = Bars::default();
                assert_eq!(inner.bands.len(), 64);
                assert!(same(inner.low, intended.low), "{:?}", inner.low);
                assert!(same(inner.high, intended.high), "{:?}", inner.high);
                assert_eq!(inner.background, intended.background);
            }
            source_destroy(source);
        }
    }

    #[test]
    fn the_dialog_offers_every_style() {
        unsafe {
            let props = source_properties(null_mut());
            let list = obs_properties_get(props, KEY_STYLE.as_ptr() as *const c_char);
            let offered: Vec<i64> = (0..obs_property_list_item_count(list))
                .map(|index| obs_property_list_item_int(list, index))
                .collect();
            let styles = Style::ALL.map(|style| style.index());
            assert_eq!(offered, styles);
            obs_properties_destroy(props);
        }
    }

    /// Hand a block over the way libobs does, on both channels.
    unsafe fn hear(block: &[f32]) {
        let mut data = AudioData {
            data: [null_mut(); 8],
            frames: block.len() as u32,
            timestamp: 0,
        };
        data.data[0] = block.as_ptr() as *mut u8;
        data.data[1] = block.as_ptr() as *mut u8;
        audio_callback(null_mut(), 0, &mut data);
    }

    /// The only test that uses the shared analyser; another would disturb it.
    #[test]
    fn every_source_of_a_frame_shows_the_whole_range() {
        unsafe {
            let sources = [64, 128, 32].map(|bands| saved(&[(KEY_BANDS, bands)]));
            // Far too much of a low tone first: only the newest window counts.
            hear(&[0.9; FFT_SIZE * 3]);
            assert_eq!(INBOX.lock().unwrap().len(), FFT_SIZE);
            // A tone near the top of the range, in band 59 of 64. It comes in blocks,
            // and none is lost while a tick is analysing.
            let tone: Vec<f32> = (0..FFT_SIZE)
                .map(|i| (std::f32::consts::TAU * 10_000.0 * i as f32 / SAMPLE_RATE).sin())
                .collect();
            let analysing = Shared::lock();
            tone.chunks(1024).for_each(|block| hear(block));
            drop(analysing);
            assert_eq!(*INBOX.lock().unwrap(), tone);
            // A block with one channel only is none.
            let mut half = AudioData {
                data: [null_mut(); 8],
                frames: 1024,
                timestamp: 0,
            };
            half.data[0] = tone.as_ptr() as *mut u8;
            audio_callback(null_mut(), 0, &mut half);
            half.data.swap(0, 1);
            audio_callback(null_mut(), 0, &mut half);
            assert_eq!(*INBOX.lock().unwrap(), tone);
            // The overlay can be the only listener, or share a frame with the
            // standalone sources below without taking their samples away.
            let mut meters = Meter::from_style(
                &lyra_style::Style::from_json(include_str!("../../../styles/side-a/style.json"))
                    .unwrap(),
            );
            let audio = Meter::tick(&mut meters, Instant::now());
            assert!(audio.treble > 0.5 && audio.bass < 0.05 && audio.beat < 0.05);
            assert_eq!(meters[0].bands.len(), 10);
            assert!(meters[0].bands[9] > 0.5);
            assert!(meters[0].bands[0] < 0.1);
            for source in sources {
                source_tick(source, 0.016);
                assert!(INBOX.lock().unwrap().is_empty(), "heard once");
                assert!(lock(source).unwrap().fresh, "to be drawn");
            }
            for source in sources {
                let bars = lock(source).unwrap().bands.clone();
                let loudest = (0..bars.len())
                    .max_by(|a, b| bars[*a].total_cmp(&bars[*b]))
                    .unwrap();
                let place = loudest as f32 / bars.len() as f32;
                assert!(bars[loudest] > 0.5, "{} bars are dark", bars.len());
                assert!(
                    (place - 59.0 / 64.0).abs() < 1.0 / 32.0,
                    "bar {loudest} of {}",
                    bars.len()
                );
                source_destroy(source);
            }
            // Where nothing is heard any more, they fall with the time that passes.
            let now = Instant::now() + Duration::from_secs(1);
            let loudest = |now| Shared::lock().levels(now).into_iter().fold(0.0, f32::max);
            hear(&[0.0; FFT_SIZE]);
            let first = loudest(now);
            assert_eq!(loudest(now), first, "the same frame");
            let later = loudest(now + Duration::from_millis(100));
            assert!(later < first * 0.95, "{first} then {later}");
        }
    }

    #[test]
    fn the_history_grows_by_one_row_a_frame() {
        unsafe {
            let source = saved(&[(KEY_WIDTH, 160), (KEY_HEIGHT, 40)]);
            let rows_after = |frames: usize| {
                for _ in 0..frames {
                    // What a tick leaves behind, then two displays showing it.
                    lock(source).unwrap().fresh = true;
                    source_render(source, null_mut());
                    let drawn = lock(source).unwrap().history.len();
                    source_render(source, null_mut());
                    assert_eq!(lock(source).unwrap().history.len(), drawn);
                }
                lock(source).unwrap().history.len()
            };
            assert_eq!(rows_after(0), 0);
            assert!(lock(source).unwrap().bgra.is_empty());
            assert_eq!(rows_after(1), 1);
            // The background, which is translucent: straight colours for OBS.
            let frame = lock(source).unwrap().bgra.clone();
            assert_eq!(frame.len(), 160 * 40 * 4);
            let off = |channel: usize, value: u8| frame[channel].abs_diff(value);
            assert!(
                off(0, 23) < 2 && off(1, 13) < 2 && off(2, 8) < 2 && frame[3] == 217,
                "{:?}",
                &frame[..4]
            );
            assert_eq!(rows_after(100), Bars::default().history);

            // Rows of another width would be drawn askew.
            let settings = obs_data_create();
            source_defaults(settings);
            obs_data_set_int(settings, KEY_BANDS.as_ptr() as *const c_char, 32);
            source_update(source, settings);
            obs_data_release(settings);
            assert_eq!(rows_after(0), 0);
            source_destroy(source);
        }
    }
}
