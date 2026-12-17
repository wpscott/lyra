//! FFI declarations for the slice of libobs this plugin uses.
//!
//! Hand-written on purpose: `obs_source_info` is truncated after `video_render`
//! and registered with an explicit size, so the struct only has to match the
//! prefix of whatever libobs the user runs. That is the mechanism OBS provides
//! for plugins built against an older SDK, and it is why the layout below is
//! worth a comment per field.

#![allow(non_snake_case, dead_code)]

use std::ffi::{c_char, c_void};

/// `enum obs_source_type`
pub const OBS_SOURCE_TYPE_INPUT: i32 = 0;

/// `OBS_SOURCE_VIDEO`: OBS supplies the default effect and expects us to set
/// its `image` parameter. Custom draw would leave no active effect, and
/// `obs_source_draw` refuses to work without one.
pub const OUTPUT_FLAGS: u32 = 1 << 0;

/// `enum gs_color_format`
pub const GS_BGRA: u32 = 5;

/// `LOG_WARNING` from libobs log levels.
pub const LOG_WARNING: i32 = 200;

/// `LOG_INFO` from libobs log levels: informational, not a problem.
pub const LOG_INFO: i32 = 300;

/// `LOG_DEBUG` from libobs log levels: written only with `--verbose`.
pub const LOG_DEBUG: i32 = 400;

/// `GS_DYNAMIC`: the texture is written from the CPU every frame.
pub const GS_DYNAMIC: u32 = 1 << 1;

/// `enum obs_combo_type`: a plain drop-down. 0 is "invalid" in both of these, and
/// libobs takes no entry for a list like that.
pub const OBS_COMBO_TYPE_LIST: u32 = 2;

/// `enum obs_combo_format`: the stored value is an integer.
pub const OBS_COMBO_FORMAT_INT: u32 = 1;

/// `enum obs_combo_format`: the stored value is a string.
pub const OBS_COMBO_FORMAT_STRING: u32 = 3;

pub type GetNameFn = unsafe extern "C" fn(*mut c_void) -> *const c_char;
pub type CreateFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
pub type DestroyFn = unsafe extern "C" fn(*mut c_void);
pub type WidthFn = unsafe extern "C" fn(*mut c_void) -> u32;
pub type DefaultsFn = unsafe extern "C" fn(*mut c_void);
pub type PropertiesFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;

/// The button callback type: props, property, and the data given at registration.
pub type ClickedFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool;
/// props, modified property, settings. A true result rebuilds the controls.
pub type ModifiedFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool;
pub type UpdateFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
pub type VoidFn = unsafe extern "C" fn(*mut c_void);
pub type TickFn = unsafe extern "C" fn(*mut c_void, f32);
pub type RenderFn = unsafe extern "C" fn(*mut c_void, *mut c_void);

/// Prefix of `struct obs_source_info` up to and including `video_render`.
#[repr(C)]
pub struct ObsSourceInfo {
    pub id: *const c_char,                    // 0
    pub type_: i32,                           // 8
    pub output_flags: u32,                    // 12
    pub get_name: Option<GetNameFn>,          // 16
    pub create: Option<CreateFn>,             // 24
    pub destroy: Option<DestroyFn>,           // 32
    pub get_width: Option<WidthFn>,           // 40
    pub get_height: Option<WidthFn>,          // 48
    pub get_defaults: Option<DefaultsFn>,     // 56
    pub get_properties: Option<PropertiesFn>, // 64
    pub update: Option<UpdateFn>,             // 72
    pub activate: Option<VoidFn>,             // 80
    pub deactivate: Option<VoidFn>,           // 88
    pub show: Option<VoidFn>,                 // 96
    pub hide: Option<VoidFn>,                 // 104
    pub video_tick: Option<TickFn>,           // 112
    pub video_render: Option<RenderFn>,       // 120
}

/// Bytes covered by [`ObsSourceInfo`]; libobs copies exactly this much.
pub const SOURCE_INFO_SIZE: usize = std::mem::size_of::<ObsSourceInfo>();

extern "C" {
    pub fn obs_register_source_s(info: *const ObsSourceInfo, size: usize);
    pub fn obs_get_version_string() -> *const c_char;
    pub fn blog(level: i32, format: *const c_char, ...);
    pub fn obs_enter_graphics();
    pub fn obs_leave_graphics();

    pub fn gs_effect_get_param_by_name(effect: *mut c_void, name: *const c_char) -> *mut c_void;
    pub fn gs_effect_set_texture(param: *mut c_void, texture: *mut c_void);
    pub fn gs_draw_sprite(texture: *mut c_void, flip: u32, width: u32, height: u32);

    /// Draw a texture with the default effect, binding the vertex shader and the
    /// technique for us. This is the only safe way to draw from a non-custom-draw
    /// source: `gs_draw_sprite` on its own has no shader bound and libobs reports
    /// "No vertex shader specified".
    pub fn obs_source_draw(texture: *mut c_void, x: i32, y: i32, cx: u32, cy: u32, flip: bool);

    pub fn gs_texture_create(
        width: u32,
        height: u32,
        color_format: u32,
        levels: u32,
        data: *const *const u8,
        flags: u32,
    ) -> *mut c_void;
    pub fn gs_texture_set_image(tex: *mut c_void, data: *const u8, linesize: u32, invert: bool);
    pub fn gs_texture_destroy(tex: *mut c_void);

    pub fn obs_properties_create() -> *mut c_void;
    pub fn obs_properties_get(props: *mut c_void, name: *const c_char) -> *mut c_void;
    pub fn obs_property_set_enabled(property: *mut c_void, enabled: bool);
    pub fn obs_property_set_modified_callback(property: *mut c_void, callback: ModifiedFn);
    pub fn obs_source_get_settings(source: *mut c_void) -> *mut c_void;
    pub fn obs_source_update(source: *mut c_void, settings: *mut c_void);
    pub fn obs_data_unset_user_value(settings: *mut c_void, name: *const c_char);
    pub fn obs_data_erase(settings: *mut c_void, name: *const c_char);
    pub fn obs_properties_add_int(
        props: *mut c_void,
        name: *const c_char,
        description: *const c_char,
        min: i32,
        max: i32,
        step: i32,
    ) -> *mut c_void;
    pub fn obs_properties_destroy(props: *mut c_void);

    pub fn obs_data_set_default_int(settings: *mut c_void, name: *const c_char, value: i64);
    pub fn obs_data_get_int(settings: *mut c_void, name: *const c_char) -> i64;
    pub fn obs_data_set_default_bool(settings: *mut c_void, name: *const c_char, value: bool);
    pub fn obs_data_set_bool(settings: *mut c_void, name: *const c_char, value: bool);
    pub fn obs_data_get_bool(settings: *mut c_void, name: *const c_char) -> bool;

    /// Whether the user set this value, as opposed to it being the default.
    pub fn obs_data_has_user_value(settings: *mut c_void, name: *const c_char) -> bool;
    pub fn obs_data_set_default_string(
        settings: *mut c_void,
        name: *const c_char,
        value: *const c_char,
    );
    pub fn obs_data_get_string(settings: *mut c_void, name: *const c_char) -> *const c_char;

    pub fn obs_properties_add_bool(
        props: *mut c_void,
        name: *const c_char,
        description: *const c_char,
    ) -> *mut c_void;

    pub fn obs_properties_add_color(
        props: *mut c_void,
        name: *const c_char,
        description: *const c_char,
    ) -> *mut c_void;

    /// The font picker: OBS opens its own dialog and stores the result as a
    /// sub-object with face, style, size and flags.
    pub fn obs_properties_add_font(
        props: *mut c_void,
        name: *const c_char,
        description: *const c_char,
    ) -> *mut c_void;

    pub fn obs_data_create() -> *mut c_void;
    pub fn obs_data_release(data: *mut c_void);
    pub fn obs_data_set_string(data: *mut c_void, name: *const c_char, value: *const c_char);
    pub fn obs_data_set_int(data: *mut c_void, name: *const c_char, value: i64);
    pub fn obs_data_set_default_obj(settings: *mut c_void, name: *const c_char, value: *mut c_void);
    pub fn obs_data_set_obj(settings: *mut c_void, name: *const c_char, value: *mut c_void);
    pub fn obs_data_get_obj(settings: *mut c_void, name: *const c_char) -> *mut c_void;

    /// `OBS_COMBO_TYPE_LIST`, for a plain drop-down.
    pub fn obs_properties_add_list(
        props: *mut c_void,
        name: *const c_char,
        description: *const c_char,
        type_: u32,
        format: u32,
    ) -> *mut c_void;

    pub fn obs_property_list_add_int(
        property: *mut c_void,
        name: *const c_char,
        value: i64,
    ) -> usize;
    pub fn obs_property_list_add_string(
        property: *mut c_void,
        name: *const c_char,
        value: *const c_char,
    ) -> usize;

    /// A button that runs callback, with the source passed back as its data.
    pub fn obs_properties_add_button2(
        props: *mut c_void,
        name: *const c_char,
        description: *const c_char,
        callback: ClickedFn,
        private_data: *mut c_void,
    ) -> *mut c_void;
}

/// `enum audio_format`: AUDIO_FORMAT_FLOAT_PLANAR, which libobs converts for us.
pub const AUDIO_FORMAT_FLOAT_PLANAR: u32 = 8;

/// `enum speaker_layout`: SPEAKERS_STEREO.
pub const SPEAKERS_STEREO: u32 = 2;

/// `struct audio_convert_info`
#[repr(C)]
pub struct AudioConvertInfo {
    pub samples_per_sec: u32,
    pub format: u32,
    pub speakers: u32,
    pub allow_clipping: bool,
}

/// `struct audio_data`
#[repr(C)]
pub struct AudioData {
    pub data: [*mut u8; 8],
    pub frames: u32,
    pub timestamp: u64,
}

pub type AudioOutputCallback = unsafe extern "C" fn(*mut c_void, usize, *mut AudioData);

extern "C" {
    pub fn obs_add_raw_audio_callback(
        mix_idx: usize,
        conversion: *const AudioConvertInfo,
        callback: AudioOutputCallback,
        param: *mut c_void,
    );
    pub fn obs_remove_raw_audio_callback(
        mix_idx: usize,
        callback: AudioOutputCallback,
        param: *mut c_void,
    );
}

/// `log_handler_t`. A `va_list` points to the first argument.
#[cfg(test)]
pub type LogHandler = unsafe extern "C" fn(i32, *const c_char, *const *const c_char, *mut c_void);

// What a dialog would show and what the log would say, for the tests.
#[cfg(test)]
extern "C" {
    pub fn base_set_log_handler(handler: LogHandler, param: *mut c_void);
    pub fn obs_property_enabled(property: *mut c_void) -> bool;
    pub fn obs_property_modified(property: *mut c_void, settings: *mut c_void) -> bool;
    pub fn obs_properties_apply_settings(props: *mut c_void, settings: *mut c_void);
    pub fn obs_properties_first(props: *mut c_void) -> *mut c_void;
    /// Moves `property` to the one below it, or to null after the last.
    pub fn obs_property_next(property: *mut *mut c_void) -> bool;
    pub fn obs_property_name(property: *mut c_void) -> *const c_char;
    pub fn obs_property_list_item_count(property: *mut c_void) -> usize;
    pub fn obs_property_list_item_int(property: *mut c_void, index: usize) -> i64;
    pub fn obs_property_list_item_string(property: *mut c_void, index: usize) -> *const c_char;
}
