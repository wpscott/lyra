//! What Windows knows about Chinese text: an old encoding, and which simplified
//! character a traditional one became.

#![cfg(windows)]
#![allow(unsafe_code)]

use windows::core::w;
use windows::Win32::Foundation::LPARAM;
use windows::Win32::Globalization::{
    LCMapStringEx, MultiByteToWideChar, LCMAP_SIMPLIFIED_CHINESE, MB_ERR_INVALID_CHARS,
};

/// GB 18030, which contains GBK.
const GB18030: u32 = 54936;

/// Decode GBK, or return `None` when any of it is something else.
pub fn decode_gbk(bytes: &[u8]) -> Option<String> {
    let convert = |out| unsafe { MultiByteToWideChar(GB18030, MB_ERR_INVALID_CHARS, bytes, out) };
    // Asked with nowhere to write, it says how much there is to write.
    let mut wide = vec![0u16; usize::try_from(convert(None)).ok()?];
    let written = usize::try_from(convert(Some(&mut wide))).ok()?;
    (written > 0).then(|| String::from_utf16(&wide[..written]).ok())?
}

/// The text in simplified characters, one for one.
pub fn simplified(text: &str) -> String {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut out = vec![0u16; wide.len()];
    let written = unsafe {
        LCMapStringEx(
            w!("zh-CN"),
            LCMAP_SIMPLIFIED_CHINESE,
            &wide,
            Some(&mut out),
            None,
            None,
            LPARAM(0),
        )
    };
    match usize::try_from(written) {
        Ok(written) if written == wide.len() => String::from_utf16_lossy(&out),
        _ => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gbk_is_decoded_strictly() {
        assert_eq!(decode_gbk(b"a\xc4\xe3\xba\xc3").as_deref(), Some("a你好"));
        assert_eq!(
            decode_gbk(b"\xee^").as_deref(),
            Some("頭"),
            "beyond GB 2312"
        );
        assert_eq!(decode_gbk(b"caf\xe9 noir"), None);
        assert_eq!(decode_gbk(b"\xc4"), None, "half a character");
        assert_eq!(decode_gbk(b""), None);
    }

    #[test]
    fn traditional_characters_become_simplified_ones() {
        assert_eq!(simplified("張國榮 Leslie"), "张国荣 Leslie");
        assert_eq!(simplified("张国荣"), "张国荣");
        assert_eq!(simplified("宇多田ヒカル"), "宇多田ヒカル");
        assert_eq!(simplified(""), "");
    }
}
