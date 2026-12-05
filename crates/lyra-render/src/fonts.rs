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
///
/// The registry names most families in English. A dialog shows them in the
/// language of the desktop, so OBS stores "微软雅黑" where the registry says
/// "Microsoft YaHei". The resolver hands a name the registry lacks to Windows,
/// which answers with the names its font has in other languages.
pub fn resolve_face(family: &str, bold: bool, italic: bool) -> Option<(PathBuf, u32)> {
    if family.trim().is_empty() {
        return None;
    }

    #[cfg(windows)]
    {
        let entries = all_entries();
        find(&entries, family, bold, italic).or_else(|| {
            other_names(family)
                .iter()
                .find_map(|name| find(&entries, name, bold, italic))
        })
    }

    #[cfg(not(windows))]
    {
        let _ = (bold, italic);
        None
    }
}

/// The registry value for a family and style, most specific first.
#[cfg(windows)]
fn find(
    entries: &[(String, String)],
    family: &str,
    bold: bool,
    italic: bool,
) -> Option<(PathBuf, u32)> {
    let fonts_dir = std::env::var_os("WINDIR")
        .map(|root| PathBuf::from(root).join("Fonts"))
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\Fonts"));

    for wanted in &candidates(family, bold, italic) {
        for (display, file) in entries {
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

/// The other names of the family Windows knows as `family`, in every language its
/// font names itself in.
///
/// Windows matches a family by its English name and by the one in the language
/// of the desktop. An unknown family returns a substitute, which lacks the name
/// the caller asked for: then there is none.
#[cfg(windows)]
fn other_names(family: &str) -> Vec<String> {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateFontIndirectW, DeleteDC, DeleteObject, GetFontData, SelectObject,
        DEFAULT_CHARSET, GDI_ERROR, LOGFONTW,
    };

    /// `GetFontData` takes a table's tag as the bytes of the file, read as a
    /// little-endian number.
    const NAME: u32 = u32::from_le_bytes(*b"name");

    let family = family.trim();
    let mut logfont = LOGFONTW {
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };
    let wide: Vec<u16> = family.encode_utf16().collect();
    // The face name has room for 31 units and its terminator.
    if wide.is_empty() || wide.len() >= logfont.lfFaceName.len() {
        return Vec::new();
    }
    logfont.lfFaceName[..wide.len()].copy_from_slice(&wide);

    let mut table = Vec::new();
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Vec::new();
        }
        let font = CreateFontIndirectW(&logfont);
        if !font.is_invalid() {
            let previous = SelectObject(dc, font);
            let size = GetFontData(dc, NAME, 0, None, 0);
            if size != GDI_ERROR as u32 && size > 0 && size < 1 << 24 {
                table.resize(size as usize, 0u8);
                let read = GetFontData(dc, NAME, 0, Some(table.as_mut_ptr().cast()), size);
                if read != size {
                    table.clear();
                }
            }
            SelectObject(dc, previous);
            let _ = DeleteObject(font);
        }
        let _ = DeleteDC(dc);
    }

    let names = family_names(&table);
    if !names.iter().any(|name| name.eq_ignore_ascii_case(family)) {
        return Vec::new();
    }
    names
        .into_iter()
        .filter(|name| !name.eq_ignore_ascii_case(family))
        .collect()
}

/// The family names a `name` table holds, in every language it has them in.
///
/// Name 1 is the family as Windows groups it, name 16 the typographic family
/// that may hold more weights. Only the Unicode records are read: every font
/// Windows lists has them, and the old Macintosh ones are English at best.
fn family_names(table: &[u8]) -> Vec<String> {
    let number = |at: usize| {
        table
            .get(at..at + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    };
    let mut names: Vec<String> = Vec::new();
    let (Some(count), Some(strings)) = (number(2), number(4)) else {
        return names;
    };
    for record in 0..usize::from(count) {
        let at = 6 + record * 12;
        let (Some(platform), Some(id), Some(length), Some(offset)) =
            (number(at), number(at + 6), number(at + 8), number(at + 10))
        else {
            break;
        };
        if !matches!(platform, 0 | 3) || !matches!(id, 1 | 16) {
            continue;
        }
        let start = usize::from(strings) + usize::from(offset);
        let Some(bytes) = table.get(start..start + usize::from(length)) else {
            continue;
        };
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        let name = String::from_utf16_lossy(&units);
        let name = name.trim();
        if !name.is_empty() && !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
            names.push(name.to_string());
        }
    }
    names
}

/// Table `tag` of face `index` in a font file.
///
/// A collection (`ttcf`) says where the table directory of each face starts; a
/// single font has its directory at the start.
fn table<'a>(data: &'a [u8], index: u32, tag: &[u8; 4]) -> Option<&'a [u8]> {
    let short = |at: usize| {
        data.get(at..at + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    };
    let long = |at: usize| {
        data.get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let directory = if data.get(..4) == Some(b"ttcf".as_slice()) {
        if index >= long(8)? {
            return None;
        }
        long(12 + index as usize * 4)? as usize
    } else if index == 0 {
        0
    } else {
        return None;
    };
    for record in 0..usize::from(short(directory + 4)?) {
        let at = directory + 12 + record * 16;
        if data.get(at..at + 4)? == tag.as_slice() {
            let offset = long(at + 8)? as usize;
            let length = long(at + 12)? as usize;
            return data.get(offset..offset.checked_add(length)?);
        }
    }
    None
}

/// Whether face `index` of a font file is bold: semibold or heavier by its weight,
/// or marked bold. A font that says neither is taken for a regular one.
pub(crate) fn is_bold_face(data: &[u8], index: u32) -> bool {
    let short = |table: &[u8], at: usize| {
        table
            .get(at..at + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    };
    if let Some(os2) = table(data, index, b"OS/2") {
        let weight = short(os2, 4).unwrap_or(400);
        let selection = short(os2, 62).unwrap_or(0);
        return weight >= 600 || selection & (1 << 5) != 0;
    }
    table(data, index, b"head")
        .and_then(|head| short(head, 44))
        .map_or(false, |style| style & 1 != 0)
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

    /// A `name` table holding `(platform, language, name id, text)` records.
    fn name_table(records: &[(u16, u16, u16, &str)]) -> Vec<u8> {
        let mut table = Vec::new();
        let mut strings = Vec::new();
        let start = 6 + records.len() * 12;
        for value in [0, records.len() as u16, start as u16] {
            table.extend_from_slice(&value.to_be_bytes());
        }
        for (platform, language, id, text) in records {
            let text: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let at = strings.len() as u16;
            for value in [*platform, 1, *language, *id, text.len() as u16, at] {
                table.extend_from_slice(&value.to_be_bytes());
            }
            strings.extend_from_slice(&text);
        }
        table.extend_from_slice(&strings);
        table
    }

    #[test]
    fn a_name_table_gives_the_family_in_every_language() {
        let table = name_table(&[
            (3, 0x0409, 1, "Microsoft YaHei"),
            (3, 0x0409, 2, "Regular"),
            (3, 0x0409, 4, "Microsoft YaHei Regular"),
            (3, 0x0804, 1, "微软雅黑"),
            (3, 0x0404, 16, "微軟雅黑"),
            (3, 0x0411, 1, "microsoft yahei"),
            (1, 0, 1, "Macintosh"),
        ]);
        assert_eq!(
            family_names(&table),
            vec!["Microsoft YaHei", "微软雅黑", "微軟雅黑"],
            "families only, each once, the Macintosh ones left out"
        );
        // Cut short, it says what it can, and nothing rather than a panic.
        assert!(family_names(&table[..20]).is_empty());
        assert!(family_names(&[]).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_a_family_in_its_other_languages() {
        if resolve("Microsoft YaHei").is_none() {
            eprintln!("Microsoft YaHei is not installed, skipping");
            return;
        }
        // Windows matches the English name, and this font names itself in Chinese
        // on this machine.
        let names = other_names("Microsoft YaHei");
        assert!(names.iter().any(|name| name == "微软雅黑"), "{names:?}");
        assert!(!names.iter().any(|name| name == "Microsoft YaHei"));
        // Windows draws a family it does not know with another one, which is not
        // taken for it.
        assert!(other_names("Definitely Not A Font 12345").is_empty());
        assert!(other_names("  ").is_empty());
        assert!(
            other_names(&"x".repeat(40)).is_empty(),
            "too long to ask for"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_family_resolves_by_the_name_a_dialog_shows() {
        let Some(regular) = resolve_face("Microsoft YaHei", false, false) else {
            eprintln!("Microsoft YaHei is not installed, skipping");
            return;
        };
        // OBS on a Chinese desktop stores "微软雅黑". Windows elsewhere may not
        // match Chinese names at all, and dialogs there show the English ones.
        if other_names("微软雅黑").is_empty() {
            eprintln!("this Windows does not match Chinese family names, skipping");
            return;
        }
        assert_eq!(
            resolve_face("微软雅黑", false, false),
            Some(regular.clone())
        );
        let bold = resolve_face("Microsoft YaHei", true, false).expect("its bold face");
        assert_ne!(bold, regular);
        assert_eq!(resolve_face("微软雅黑", true, false), Some(bold));
        if let Some(simsun) = resolve_face("SimSun", false, false) {
            assert_eq!(resolve_face("宋体", false, false), Some(simsun));
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_face_says_whether_it_is_bold() {
        let bold = |family: &str, style: bool| -> Option<bool> {
            let (path, index) = resolve_face(family, style, false)?;
            let data = std::fs::read(path).ok()?;
            Some(is_bold_face(&data, index))
        };
        assert_eq!(bold("Arial", false), Some(false));
        assert_eq!(bold("Arial", true), Some(true));
        // Heavy by its weight alone.
        if let Some(black) = bold("Arial Black", false) {
            assert!(black, "Arial Black");
        }
        // The second face of a collection.
        if let Some(face) = bold("Microsoft YaHei UI", true) {
            assert!(face, "Microsoft YaHei UI Bold");
        }
        // SimHei ships one face, so asking for bold gives the regular one.
        if let Some(simhei) = bold("SimHei", true) {
            assert!(!simhei, "SimHei");
        }
        assert!(!is_bold_face(b"not a font at all", 0));
        assert!(!is_bold_face(&[], 3));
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
