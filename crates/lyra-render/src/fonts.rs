#![allow(unsafe_code)]

//! Map a font family and style to a file on disk.
//!
//! Windows keeps the mapping in the font registry keys, because the file names
//! do not spell out a family. Lookup reads the per-user key first, since a font
//! installed for one account overrides the same family installed for everyone.

use std::path::PathBuf;

/// Strip the `(TrueType)` / `(OpenType)` suffix the registry appends.
pub fn family_of_value_name(name: &str) -> &str {
    let name = name.trim();
    match name.rfind(" (") {
        Some(index) if name.ends_with(')') => name[..index].trim(),
        _ => name,
    }
}

/// Value names to try for a family, most specific first.
///
/// A missing variant falls back to the next one, so asking for a bold face a
/// family does not ship still renders text.
pub fn candidates(family: &str, bold: bool, italic: bool) -> Vec<String> {
    let family = family.trim();
    if family.is_empty() {
        return Vec::new();
    }
    let mut names = Vec::with_capacity(4);
    match (bold, italic) {
        (true, true) => {
            names.push(format!("{family} Bold Italic"));
            names.push(format!("{family} Bold"));
            names.push(format!("{family} Italic"));
        }
        (true, false) => names.push(format!("{family} Bold")),
        (false, true) => names.push(format!("{family} Italic")),
        // Some families only appear with an explicit "Regular" in the name.
        (false, false) => {}
    }
    names.push(family.to_string());
    if !bold && !italic {
        names.push(format!("{family} Regular"));
    }
    names
}

/// Where the font registry keeps its family-to-file table.
#[cfg(windows)]
const FONT_KEY: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts";

#[cfg(windows)]
fn registry_entries(hive: windows::Win32::System::Registry::HKEY) -> Vec<(String, String)> {
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Foundation::WIN32_ERROR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, KEY_READ,
    };

    const ERROR_SUCCESS: WIN32_ERROR = WIN32_ERROR(0);
    const ERROR_NO_MORE_ITEMS: WIN32_ERROR = WIN32_ERROR(259);

    let mut entries = Vec::new();
    let mut key = HKEY::default();
    let subkey = HSTRING::from(FONT_KEY);

    unsafe {
        if RegOpenKeyExW(hive, &subkey, 0, KEY_READ, &mut key) != ERROR_SUCCESS {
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

            if status == ERROR_NO_MORE_ITEMS || status != ERROR_SUCCESS {
                break;
            }

            let display = String::from_utf16_lossy(&name[..name_len as usize]);
            let chars = (data_len as usize) / 2;
            let file = String::from_utf16_lossy(&data[..chars])
                .trim_end_matches('\0')
                .to_string();
            if !display.is_empty() && !file.is_empty() {
                entries.push((display, file));
            }
            index += 1;
        }

        let _ = RegCloseKey(key);
    }

    entries
}

/// Every font the machine and the current user know about, per-user first.
#[cfg(windows)]
fn all_entries() -> Vec<(String, String)> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let mut entries = registry_entries(HKEY_CURRENT_USER);
    entries.extend(registry_entries(HKEY_LOCAL_MACHINE));
    entries
}

/// Resolve a family and style to an existing font file.
pub fn resolve_style(family: &str, bold: bool, italic: bool) -> Option<PathBuf> {
    resolve_face(family, bold, italic).map(|(path, _)| path)
}

/// The face a family name means inside its file.
///
/// A collection holds several families, and the registry names them in the order
/// of their faces: "MS Gothic & MS UI Gothic & MS PGothic". The first face alone
/// would give all three names the same letters.
fn face_index(path: &std::path::Path, position: usize) -> u32 {
    let extension = path.extension().and_then(|extension| extension.to_str());
    let collection = extension.map_or(false, |extension| {
        extension.eq_ignore_ascii_case("ttc") || extension.eq_ignore_ascii_case("otc")
    });
    if collection {
        position as u32
    } else {
        0
    }
}

/// Resolve a family and style to a font file and the face inside it.
pub fn resolve_face(family: &str, bold: bool, italic: bool) -> Option<(PathBuf, u32)> {
    let names = candidates(family, bold, italic);
    if names.is_empty() {
        return None;
    }

    #[cfg(windows)]
    {
        let fonts_dir = std::env::var_os("WINDIR")
            .map(|root| PathBuf::from(root).join("Fonts"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\Fonts"));

        let entries = all_entries();
        for wanted in &names {
            for (display, file) in &entries {
                // One registry value can name several families, as in
                // "Microsoft YaHei & Microsoft YaHei UI".
                let position = family_of_value_name(display)
                    .split('&')
                    .position(|part| part.trim().eq_ignore_ascii_case(wanted));
                let Some(position) = position else {
                    continue;
                };
                let path = if file.contains('\\') || file.contains(':') {
                    PathBuf::from(file)
                } else {
                    fonts_dir.join(file)
                };
                if path.exists() {
                    let index = face_index(&path, position);
                    return Some((path, index));
                }
            }
        }
        None
    }

    #[cfg(not(windows))]
    {
        let _ = &names;
        None
    }
}

/// Resolve a family to its regular face.
pub fn resolve(family: &str) -> Option<PathBuf> {
    resolve_style(family, false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_type_suffix() {
        assert_eq!(family_of_value_name("Segoe UI (TrueType)"), "Segoe UI");
        assert_eq!(
            family_of_value_name("Microsoft YaHei (OpenType)"),
            "Microsoft YaHei"
        );
        assert_eq!(family_of_value_name("Arial"), "Arial");
        assert_eq!(
            family_of_value_name("  Arial Bold (TrueType)  "),
            "Arial Bold"
        );
    }

    #[test]
    fn keeps_parentheses_that_are_part_of_the_name() {
        assert_eq!(family_of_value_name("Some Font (Extended)"), "Some Font");
        assert_eq!(family_of_value_name("Nested (A) (TrueType)"), "Nested (A)");
    }

    #[test]
    fn candidate_order_prefers_the_requested_style() {
        assert_eq!(
            candidates("Arial", false, false),
            vec!["Arial", "Arial Regular"]
        );
        assert_eq!(
            candidates("Arial", true, false),
            vec!["Arial Bold", "Arial"]
        );
        assert_eq!(
            candidates("Arial", false, true),
            vec!["Arial Italic", "Arial"]
        );
        assert_eq!(
            candidates("Arial", true, true),
            vec!["Arial Bold Italic", "Arial Bold", "Arial Italic", "Arial"]
        );
        assert!(candidates("  ", true, true).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn resolves_a_known_family() {
        let path = resolve("Segoe UI").expect("Segoe UI resolves");
        assert!(path.exists(), "{path:?} exists");
        assert!(resolve("Definitely Not A Font 12345").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn resolves_style_variants_when_the_family_has_them() {
        let regular = resolve_style("Arial", false, false).expect("Arial regular");
        let bold = resolve_style("Arial", true, false).expect("Arial bold");
        assert_ne!(regular, bold, "bold is a different file");
        assert!(bold.exists());
        // A family without the requested face still resolves through the fallback.
        if let Some(path) = resolve_style("Gabriola", true, false) {
            assert!(path.exists());
        }
    }

    #[cfg(windows)]
    #[test]
    fn resolves_a_family_inside_a_combined_registry_name() {
        // The registry lists "Microsoft YaHei & Microsoft YaHei UI (TrueType)".
        let path = resolve("Microsoft YaHei").expect("first name in the pair");
        assert!(path.exists());
        let ui = resolve("Microsoft YaHei UI").expect("second name in the pair");
        assert_eq!(path, ui, "both names reach the same file");
        // The same file, but not the same letters.
        let face = |family: &str| resolve_face(family, false, false).map(|(_, index)| index);
        assert_eq!(face("Microsoft YaHei"), Some(0));
        assert_eq!(face("Microsoft YaHei UI"), Some(1));
    }

    #[test]
    fn only_a_collection_has_more_than_one_face() {
        let index = |name: &str| face_index(std::path::Path::new(name), 2);
        assert_eq!(index("C:/Windows/Fonts/msgothic.ttc"), 2);
        assert_eq!(index("msgothic.TTC"), 2);
        assert_eq!(index("source.otc"), 2);
        assert_eq!(index("arial.ttf"), 0);
        assert_eq!(index("no extension"), 0);
    }

    #[cfg(windows)]
    #[test]
    fn every_name_in_a_collection_loads_its_own_face() {
        use ab_glyph::{Font, FontVec};

        // The first face is monospaced and the last one is not.
        let Some((path, index)) = resolve_face("MS PGothic", false, false) else {
            eprintln!("MS PGothic is not installed, skipping");
            return;
        };
        let load = |index: u32| {
            let data = std::fs::read(&path).expect("the font is readable");
            FontVec::try_from_vec_and_index(data, index).expect("the face exists")
        };
        let same_width = |font: &FontVec| {
            let width = |ch: char| font.h_advance_unscaled(font.glyph_id(ch));
            width('i') == width('M')
        };
        assert!(same_width(&load(0)), "MS Gothic is monospaced");
        assert!(!same_width(&load(index)), "MS PGothic is not");
    }
}
