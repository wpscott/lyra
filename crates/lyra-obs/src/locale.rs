//! Translations, loaded from the plugin's own locale files.
//!
//! libobs has an API for this (`obs_module_get_locale_text`), but calling it
//! during `obs_module_load` crashed OBS 33.0.3 on this machine — the log stopped
//! at the call and the next launch reported an unclean shutdown — so the table
//! is built here instead, from the same files OBS would have read:
//!
//! ```text
//! plugins/lyra_obs/data/locale/<lang>.ini        (OBS 33 layout)
//! data/obs-plugins/lyra_obs/locale/<lang>.ini    (legacy layout)
//! ```
//!
//! The language comes from Windows, so the plugin speaks whatever the user's
//! copy of Windows does. `LYRA_OBS_LANG` overrides it, which is how each language
//! can be checked without changing the machine's settings.

use std::collections::HashMap;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The entries for the active language, keyed without the trailing NUL.
static TABLE: OnceLock<HashMap<String, CString>> = OnceLock::new();

/// The language that was loaded, for the log line at startup.
static LANGUAGE: OnceLock<String> = OnceLock::new();

/// The translation for a key, if the active language has one.
pub(crate) fn lookup(key: &str) -> Option<&'static CString> {
    TABLE.get_or_init(load).get(key)
}

/// A translated label as a C string, or the English fallback.
pub(crate) fn label(key: &str, fallback: &'static [u8]) -> *const std::ffi::c_char {
    match lookup(key) {
        Some(text) => text.as_ptr(),
        None => fallback.as_ptr() as *const std::ffi::c_char,
    }
}

/// A translated string, or the English fallback.
pub(crate) fn string(key: &str, fallback: &str) -> String {
    match lookup(key) {
        Some(text) => text.to_string_lossy().into_owned(),
        None => fallback.to_string(),
    }
}

/// The language the plugin is speaking, as a tag like `zh-CN`.
pub(crate) fn language() -> &'static str {
    LANGUAGE.get_or_init(|| std::env::var("LYRA_OBS_LANG").unwrap_or_else(|_| system_language()))
}

fn load() -> HashMap<String, CString> {
    let language = language();
    let mut table = HashMap::new();

    if let Some(dir) = locale_dir() {
        // A missing file is not an error: English text ships in the binary.
        let candidates = [
            dir.join(format!("{language}.ini")),
            dir.join(format!(
                "{}.ini",
                language.split('-').next().unwrap_or(language)
            )),
            dir.join("en-US.ini"),
        ];
        for path in candidates {
            if let Some(entries) = read_ini(&path) {
                for (key, value) in entries {
                    if let Ok(text) = CString::new(value) {
                        table.entry(key).or_insert(text);
                    }
                }
                if !table.is_empty() {
                    break;
                }
            }
        }
    }

    table
}

/// Where this DLL's locale files live.
///
/// The new layout keeps them beside the module, the legacy one under the OBS
/// data directory; both are tried, nearest first.
fn locale_dir() -> Option<PathBuf> {
    let module = module_path()?;
    let folder = module.parent()?;

    let modern = folder.join("data").join("locale");
    if modern.is_dir() {
        return Some(modern);
    }

    // <install>/obs-plugins/64bit/x.dll -> <install>/data/obs-plugins/<module>/locale
    let install = folder.parent()?.parent()?;
    let name = module.file_stem()?.to_string_lossy().into_owned();
    let legacy = install
        .join("data")
        .join("obs-plugins")
        .join(name)
        .join("locale");
    if legacy.is_dir() {
        return Some(legacy);
    }
    None
}

#[cfg(windows)]
pub(crate) fn module_path() -> Option<PathBuf> {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };

    let mut handle = HMODULE::default();
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            windows::core::PCWSTR(module_path as *const u16),
            &mut handle,
        )
        .ok()?;

        let mut buffer = [0u16; 1024];
        let length = GetModuleFileNameW(handle, &mut buffer);
        if length == 0 {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(
            &buffer[..length as usize],
        )))
    }
}

#[cfg(not(windows))]
pub(crate) fn module_path() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn system_language() -> String {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;

    // LOCALE_NAME_MAX_LENGTH from winnls.h.
    const LOCALE_NAME_MAX_LENGTH: usize = 85;
    let mut buffer = [0u16; LOCALE_NAME_MAX_LENGTH];
    let length = unsafe { GetUserDefaultLocaleName(&mut buffer) };
    if length <= 0 {
        return "en-US".to_string();
    }
    // The count includes the terminating NUL.
    String::from_utf16_lossy(&buffer[..(length as usize).saturating_sub(1)])
}

#[cfg(not(windows))]
fn system_language() -> String {
    "en-US".to_string()
}

/// Read `Key="value"` pairs, ignoring comments and blank lines.
fn read_ini(path: &Path) -> Option<HashMap<String, String>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse_ini(&text))
}

pub(crate) fn parse_ini(text: &str) -> HashMap<String, String> {
    let mut entries = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with(';')
            || line.starts_with('#')
            || line.starts_with('[')
        {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or(value);
        if !key.is_empty() {
            entries.insert(key.to_string(), value.to_string());
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_quoted_pairs_and_skips_the_rest() {
        let table = parse_ini(
            r#"
            ; a comment
            # another
            [Section]
            Width="宽度"
            Offset=Lyric offset in milliseconds
            Empty=""

            "#,
        );
        assert_eq!(table.get("Width").map(String::as_str), Some("宽度"));
        assert_eq!(
            table.get("Offset").map(String::as_str),
            Some("Lyric offset in milliseconds")
        );
        assert_eq!(table.get("Empty").map(String::as_str), Some(""));
        assert_eq!(table.len(), 3);
    }

    #[test]
    fn the_shipped_files_load_and_agree_on_keys() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/locale");
        let english = read_ini(&root.join("en-US.ini")).expect("en-US.ini ships with the plugin");
        let chinese = read_ini(&root.join("zh-CN.ini")).expect("zh-CN.ini ships with the plugin");

        assert!(english.len() >= 20, "every label and notice is translated");
        for key in english.keys() {
            assert!(
                chinese.contains_key(key),
                "zh-CN is missing {key}, so it would fall back silently"
            );
        }
    }

    #[test]
    fn source_names_follow_the_interface_language() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/locale");
        let english = read_ini(&root.join("en-US.ini")).expect("en-US.ini ships with the plugin");
        let chinese = read_ini(&root.join("zh-CN.ini")).expect("zh-CN.ini ships with the plugin");

        assert_eq!(
            english.get("OverlayName").map(String::as_str),
            Some("Lyra Overlay")
        );
        assert_eq!(
            english.get("SpectrumName").map(String::as_str),
            Some("Lyra Spectrum")
        );
        assert_eq!(
            chinese.get("OverlayName").map(String::as_str),
            Some("Lyra 歌词叠加")
        );
        assert_eq!(
            chinese.get("SpectrumName").map(String::as_str),
            Some("Lyra 频谱")
        );
    }

    #[test]
    fn an_unknown_key_falls_back_to_the_caller_text() {
        // The table is per-process; an absent key must not panic.
        assert!(lookup("DefinitelyNotAGeneratedKey").is_none());
    }
}
