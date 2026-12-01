#![allow(unsafe_code)]

//! Map a font family name to a file on disk.
//!
//! Windows keeps the mapping in the font registry key rather than in the file
//! names, so "Segoe UI" has to be looked up rather than guessed. The lookup
//! returns the regular face; style variants live under their own value names
//! ("Segoe UI Bold") and are not what a lyric overlay wants by default.

use std::path::PathBuf;

/// Strip the `(TrueType)` / `(OpenType)` suffix the registry appends.
pub fn family_of_value_name(name: &str) -> &str {
    let name = name.trim();
    match name.rfind(" (") {
        Some(index) if name.ends_with(')') => name[..index].trim(),
        _ => name,
    }
}

/// Where the font registry keeps its family-to-file table.
#[cfg(windows)]
const FONT_KEY: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts";

#[cfg(windows)]
fn registry_entries() -> Vec<(String, String)> {
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Foundation::WIN32_ERROR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };

    const ERROR_SUCCESS: WIN32_ERROR = WIN32_ERROR(0);
    const ERROR_NO_MORE_ITEMS: WIN32_ERROR = WIN32_ERROR(259);

    let mut entries = Vec::new();
    let mut key = HKEY::default();
    let subkey = HSTRING::from(FONT_KEY);

    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, &subkey, 0, KEY_READ, &mut key) != ERROR_SUCCESS {
            return entries;
        }

        let mut index = 0;
        loop {
            let mut name = [0u16; 512];
            let mut name_len = name.len() as u32;
            let mut data = [0u16; 512];
            let mut data_len = (data.len() * 2) as u32;

            let status = RegEnumValueW(
                key,
                index,
                PWSTR(name.as_mut_ptr()),
                &mut name_len,
                None,
                None,
                Some(data.as_mut_ptr() as *mut u8),
                Some(&mut data_len),
            );

            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status != ERROR_SUCCESS {
                break;
            }

            let display = String::from_utf16_lossy(&name[..name_len as usize]);
            let chars = (data_len as usize) / 2;
            let file = String::from_utf16_lossy(&data[..chars]).trim_end_matches('\0').to_string();
            if !display.is_empty() && !file.is_empty() {
                entries.push((display, file));
            }
            index += 1;
        }

        let _ = RegCloseKey(key);
    }

    entries
}

/// Resolve a family name such as `Segoe UI` to an existing font file.
pub fn resolve(family: &str) -> Option<PathBuf> {
    let wanted = family.trim();
    if wanted.is_empty() {
        return None;
    }

    #[cfg(windows)]
    {
        let fonts_dir = std::env::var_os("WINDIR")
            .map(|root| PathBuf::from(root).join("Fonts"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\Fonts"));

        let entries = registry_entries();
        let mut exact = None;
        let mut fallback = None;
        for (display, file) in &entries {
            let name = family_of_value_name(display);
            if !name.eq_ignore_ascii_case(wanted) {
                continue;
            }
            let path = if file.contains('\\') || file.contains(':') {
                PathBuf::from(file)
            } else {
                fonts_dir.join(file)
            };
            if path.exists() {
                exact = Some(path);
                break;
            }
            if fallback.is_none() {
                fallback = Some(path);
            }
        }
        exact.or(fallback)
    }

    #[cfg(not(windows))]
    {
        let _ = wanted;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_type_suffix() {
        assert_eq!(family_of_value_name("Segoe UI (TrueType)"), "Segoe UI");
        assert_eq!(family_of_value_name("Microsoft YaHei (OpenType)"), "Microsoft YaHei");
        assert_eq!(family_of_value_name("Arial"), "Arial");
        assert_eq!(family_of_value_name("  Arial Bold (TrueType)  "), "Arial Bold");
    }

    #[test]
    fn keeps_parentheses_that_are_part_of_the_name() {
        assert_eq!(family_of_value_name("Some Font (Extended)"), "Some Font");
        assert_eq!(family_of_value_name("Nested (A) (TrueType)"), "Nested (A)");
    }

    #[cfg(windows)]
    #[test]
    fn resolves_a_known_family() {
        // Present on every Windows install this project targets.
        let path = resolve("Segoe UI").expect("Segoe UI resolves");
        assert!(path.exists(), "{path:?} exists");
        assert!(resolve("Definitely Not A Font 12345").is_none());
    }
}
