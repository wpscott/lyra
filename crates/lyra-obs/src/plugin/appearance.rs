//! Keep the dialog's inherited values and the renderer in agreement.
//! OBS stores defaults separately from the user's saved overrides.

use super::*;
use crate::color::{from_bgr, to_bgr};

pub(super) fn theme(height: u32, style: Option<&Style>) -> Theme {
    let mut theme = base_theme(height);
    if let Some(style) = style {
        style.apply_to(&mut theme);
    } else {
        theme.sung = from_bgr(DEFAULT_SUNG);
        theme.unsung = from_bgr(DEFAULT_UNSUNG);
        theme.idle = from_bgr(DEFAULT_IDLE).with_alpha(theme.idle.a);
    }
    theme
}

/// A zero-alpha fill is how packages opt out of a host's default background.
pub(super) fn panel(theme: &Theme) -> Option<Color> {
    theme.backdrop.filter(|fill| fill.a > 0.0)
}

/// Resolve the package's transparent variant before applying user overrides.
pub(super) unsafe fn apply_transparency(
    settings: *mut c_void,
    style: Option<&Style>,
    theme: &mut Theme,
) -> bool {
    let transparent = if obs_data_has_user_value(settings, KEY_TRANSPARENT.as_ptr().cast()) {
        read_bool(settings, KEY_TRANSPARENT)
    } else {
        panel(theme).is_none()
    };
    if transparent {
        if let Some(style) = style {
            let text = &style.transparent;
            theme.outline = text.outline.or(theme.outline);
            theme.unsung = text.unsung.unwrap_or(theme.unsung);
            theme.idle = text.idle.unwrap_or(theme.idle);
            theme.translation = text.translation.unwrap_or(theme.translation);
        }
    }
    transparent
}

pub(super) unsafe fn defaults(settings: *mut c_void, style: Option<&Style>) {
    let height = read_int(settings, KEY_HEIGHT, DEFAULT_HEIGHT) as u32;
    let mut theme = theme(height, style);
    apply_transparency(settings, style, &mut theme);
    let panel = panel(&theme);
    let outline = theme.outline.filter(|o| o.px > 0.0 && o.color.a > 0.0);
    let boolean =
        |key: &[u8], value| obs_data_set_default_bool(settings, key.as_ptr().cast(), value);
    let number = |key: &[u8], value| obs_data_set_default_int(settings, key.as_ptr().cast(), value);

    boolean(KEY_VERTICAL, theme.writing_mode == WritingMode::Vertical);
    boolean(KEY_ACCENT, false);
    // OBS's colour picker shows one stop. Keep the full gradient and all
    // fractional sizes in the renderer until the user edits that field.
    number(
        KEY_SUNG,
        to_bgr(theme.gradient.map_or(theme.sung, |(first, _)| first)),
    );
    number(KEY_UNSUNG, to_bgr(theme.unsung));
    number(KEY_IDLE, to_bgr(theme.idle));
    boolean(KEY_OUTLINE, outline.is_some());
    number(
        KEY_OUTLINE_PX,
        outline.map_or(DEFAULT_OUTLINE_PX, |o| {
            (o.px.round() as i64).clamp(1, MAX_OUTLINE_PX)
        }),
    );
    number(
        KEY_OUTLINE_COLOUR,
        outline.map_or(DEFAULT_OUTLINE_COLOUR, |o| to_bgr(o.color)),
    );
    boolean(KEY_TRANSPARENT, panel.is_none());
    boolean(KEY_ART_BACKDROP, panel.is_none());
    number(KEY_BACKGROUND, panel.map_or(DEFAULT_BACKGROUND, to_bgr));

    let key = KEY_FONT_SPEC.as_ptr().cast();
    if obs_data_has_user_value(settings, key) {
        return;
    }
    // libobs 33.0.3 can release the old default object without retaining
    // its replacement on a default-only item. Create a fresh entry instead.
    // A user font stays intact until reset explicitly clears the override.
    obs_data_erase(settings, key);
    let font = obs_data_create();
    if !font.is_null() {
        let text = style.map(|s| &s.text);
        let face = text.and_then(|t| t.family.as_deref()).unwrap_or_default();
        let face = CString::new(face).unwrap_or_default();
        let size = text
            .and_then(|t| t.size_px)
            .map_or(0, |_| theme.font_px.round() as i64);
        let flags = text.map_or(0, |t| i64::from(t.bold) | (i64::from(t.italic) << 1));
        let cut: &[u8] = match flags {
            1 => b"Bold\0",
            2 => b"Italic\0",
            3 => b"Bold Italic\0",
            _ => b"Regular\0",
        };
        obs_data_set_string(font, FONT_FACE.as_ptr().cast(), face.as_ptr());
        obs_data_set_int(font, FONT_SIZE.as_ptr().cast(), size);
        obs_data_set_string(font, FONT_STYLE.as_ptr().cast(), cut.as_ptr().cast());
        obs_data_set_int(font, FONT_FLAGS.as_ptr().cast(), flags);
        obs_data_set_default_obj(settings, key, font);
        obs_data_release(font);
    }
}

unsafe fn enable_controls(props: *mut c_void, settings: *mut c_void) {
    let enable = |key: &[u8], value| {
        obs_property_set_enabled(obs_properties_get(props, key.as_ptr().cast()), value);
    };
    let outline = read_bool(settings, KEY_OUTLINE);
    enable(KEY_OUTLINE_PX, outline);
    enable(KEY_OUTLINE_COLOUR, outline);
    let background = !read_bool(settings, KEY_TRANSPARENT);
    enable(KEY_ART_BACKDROP, background);
    // Both colours are still useful when a track has no cover.
    enable(KEY_BACKGROUND, background);
}

/// Update the displayed values and the controls that depend on them.
pub(super) unsafe fn refresh(
    props: *mut c_void,
    settings: *mut c_void,
    style: Option<&Style>,
) -> bool {
    defaults(settings, style);
    enable_controls(props, settings);
    true
}

pub(super) unsafe extern "C" fn toggle(
    props: *mut c_void,
    _property: *mut c_void,
    settings: *mut c_void,
) -> bool {
    guarded("refreshing appearance controls", false, || {
        let package = selected_package(settings);
        refresh(props, settings, package.as_ref().map(|(style, _)| style))
    })
}

pub(super) unsafe extern "C" fn style_changed(
    props: *mut c_void,
    _property: *mut c_void,
    settings: *mut c_void,
) -> bool {
    guarded("displaying style defaults", false, || {
        let package = selected_package(settings);
        refresh(props, settings, package.as_ref().map(|(style, _)| style))
    })
}

pub(super) unsafe fn clear_overrides(settings: *mut c_void) {
    for key in [
        KEY_FONT_SPEC,
        KEY_SUNG,
        KEY_UNSUNG,
        KEY_IDLE,
        KEY_ACCENT,
        KEY_OUTLINE,
        KEY_OUTLINE_PX,
        KEY_OUTLINE_COLOUR,
        KEY_TRANSPARENT,
        KEY_ART_BACKDROP,
        KEY_BACKGROUND,
    ] {
        obs_data_unset_user_value(settings, key.as_ptr().cast());
    }
}

pub(super) unsafe extern "C" fn restore(
    props: *mut c_void,
    property: *mut c_void,
    data: *mut c_void,
) -> bool {
    guarded("resetting appearance", false, || {
        let Some(source) = data.cast::<Source>().as_ref() else {
            return false;
        };
        let owner = source.owner;
        if owner.is_null() {
            return false;
        }
        let settings = obs_source_get_settings(owner);
        if settings.is_null() {
            return false;
        }
        clear_overrides(settings);
        let refresh = style_changed(props, property, settings);
        obs_data_release(settings);
        // The live settings have already changed. Request a redraw through
        // the regular source update path without re-applying any values.
        obs_source_update(owner, std::ptr::null_mut());
        refresh
    })
}
