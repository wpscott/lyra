//! Reads a lyric file the way it was saved.
//!
//! Files come from many programs: UTF-8 with or without a mark, UTF-16 from an old
//! Notepad, GBK from Chinese tools, and KuGou's own encrypted files. What none of
//! these can read is left alone, because the network may still have the lyric and
//! nonsense on the screen helps nobody.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use lyra_parse::{krc, qrc};

/// Anything larger is not a lyric.
const MAX_FILE: u64 = 8 * 1024 * 1024;

/// The text in a lyric file.
pub fn read(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    let mut file = File::open(path).ok()?.take(MAX_FILE + 1);
    file.read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_FILE).then(|| decode(&bytes))?
}

fn decode(bytes: &[u8]) -> Option<String> {
    let text = match bytes {
        [b'k', b'r', b'c', b'1', ..] => return krc::decode(bytes).ok(),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8(rest.to_vec()).ok()?,
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes)?,
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes)?,
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) => gbk(bytes)?,
        },
    };
    // What QQ Music and KuGou send, saved the way it came.
    if qrc::is_encrypted(&text) {
        return qrc::decrypt(&text).ok();
    }
    if krc::is_encrypted(&text) {
        return krc::decrypt(&text).ok();
    }
    Some(text)
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    let units = bytes.chunks_exact(2).map(|pair| unit([pair[0], pair[1]]));
    String::from_utf16(&units.collect::<Vec<u16>>()).ok()
}

#[cfg(windows)]
fn gbk(bytes: &[u8]) -> Option<String> {
    looks_like_gbk(bytes).then(|| crate::nls::decode_gbk(bytes))?
}

#[cfg(not(windows))]
fn gbk(_bytes: &[u8]) -> Option<String> {
    None
}

/// Whether bytes that are not UTF-8 are Chinese text in GBK.
///
/// Most text in Shift JIS, Big5 or Korean is valid GBK too, so this looks at where
/// in GBK the characters are. Everyday Chinese is in the part that came from
/// GB 2312, where Shift JIS has nothing and Big5 only half of its characters.
/// Western and Cyrillic letters sooner or later stand before a space, which no GBK
/// character ends with, and the decoder will not have it. (Japanese in EUC-JP cannot
/// be told apart, and is as good as extinct.)
#[cfg_attr(not(windows), allow(dead_code))]
fn looks_like_gbk(bytes: &[u8]) -> bool {
    let (mut all, mut common, mut early) = (0usize, 0usize, 0usize);
    let (mut hanzi, mut late) = (0usize, 0usize);
    let mut bytes = bytes.iter().copied();
    while let Some(lead) = bytes.next() {
        if lead.is_ascii() {
            continue;
        }
        let Some(trail) = bytes.next() else {
            return false;
        };
        all += 1;
        early += usize::from(lead <= 0xA0);
        if matches!(lead, 0xA1..=0xF7) && trail >= 0xA1 {
            common += 1;
            hanzi += usize::from(lead >= 0xB0);
            late += usize::from(lead >= 0xC9);
        }
    }
    // Korean has all of its syllables where GB 2312 has the first half of its
    // characters. Chinese uses both halves alike.
    let korean = hanzi >= 16 && late * 10 < hanzi;
    // Nothing in Big5 starts below A1. Traditional Chinese in GBK often does, and
    // has fewer characters in GB 2312.
    let tenths = if early > 0 { 5 } else { 8 };
    common * 10 >= all * tenths && !korean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_files_are_read_with_and_without_a_mark() {
        let text = "[00:01.00]第一句\r\n";
        let utf16 = |mark: u16, bytes: fn(u16) -> [u8; 2]| -> Vec<u8> {
            let units = std::iter::once(mark).chain(text.encode_utf16());
            units.flat_map(bytes).collect()
        };
        for bytes in [
            text.as_bytes().to_vec(),
            format!("\u{feff}{text}").into_bytes(),
            utf16(0xFEFF, u16::to_le_bytes),
            utf16(0xFEFF, u16::to_be_bytes),
        ] {
            assert_eq!(decode(&bytes).as_deref(), Some(text), "{bytes:x?}");
        }
        assert_eq!(decode(b"\xff\xfe\x00\xd8"), None, "half a surrogate pair");
        assert_eq!(decode(b"\xef\xbb\xbf\xff"), None, "a mark that lies");
    }

    /// `[0,900]<0,900,0>第一句` the way KuGou's player saves it.
    const KRC: &[u8] = b"krc18\xdb\xeaA\x8e\x83@w\xd9\x830~\xf4\xd4\x18\xa6\x97\xeb\x18\xc5\xfd\xd3\x1d\xb8\x03\x181DZ\xdb\x99";

    #[test]
    fn a_file_of_the_kugou_player_is_decrypted() {
        assert_eq!(decode(KRC).as_deref(), Some("[0,900]<0,900,0>第一句\n"));
        assert_eq!(decode(b"krc1 and then nothing of the kind"), None);
    }

    #[test]
    fn a_payload_saved_as_it_came_is_decrypted() {
        let krc = "a3JjMTjb6kGOg0B32YMwfvTUGKaX6xjF/dMduAMYMURa25k=";
        assert_eq!(
            decode(krc.as_bytes()).as_deref(),
            Some("[0,900]<0,900,0>第一句\n")
        );
        let qrc = "A6E1FAE6AA764C4A8BB946A571654C188412A6EA8418ADB324FBF58567808784";
        assert_eq!(
            decode(qrc.as_bytes()).as_deref(),
            Some("[0,900]第一句(0,900)\n")
        );
        let hex = "0123456789abcdef".repeat(8);
        assert_eq!(decode(hex.as_bytes()), None, "hex, but not from QQ");
    }

    #[test]
    fn chinese_in_gbk_is_recognised() {
        // Two names, two verses, and one in traditional characters, half of which
        // GB 2312 does not have.
        for bytes in [
            &b"[ti:\xc3\xfb\xd7\xd6]\r\n[00:01.00]one\r\n"[..],
            &b"[ar:\xb3\xc2\xb0\xd9\xc7\xbf]\r\n[00:01.00]one\r\n"[..],
            &b"[00:01.00]\xb0\xd7\xc8\xd5\xd2\xc0\xc9\xbd\xbe\xa1\xa3\xac\xbb\xc6\xba\xd3\xc8\xeb\xba\xa3\xc1\xf7\xa1\xa3\xd3\xfb\xc7\xee\xc7\xa7\xc0\xef\xc4\xbf\xa3\xac\xb8\xfc\xc9\xcf\xd2\xbb\xb2\xe3\xc2\xa5\xa1\xa3\r\n"[..],
            &b"[00:01.00]\xb4\xb2\xc7\xb0\xc3\xf7\xd4\xc2\xb9\xe2\xa3\xac\xd2\xc9\xca\xc7\xb5\xd8\xc9\xcf\xcb\xaa\r\n"[..],
            &b"[00:01.00]\xd2\xb9\x81\xed\xefL\xd3\xea\xc2\x95\xa3\xac\xbb\xa8\xc2\xe4\xd6\xaa\xb6\xe0\xc9\xd9\xa1\xa3\xc5e\xee^\xcd\xfb\xc3\xf7\xd4\xc2\xa3\xac\xb5\xcd\xee^\xcb\xbc\xb9\xca\xe0l\r\n"[..],
        ] {
            assert!(looks_like_gbk(bytes), "{bytes:x?}");
        }
    }

    #[test]
    fn text_in_another_encoding_is_not_taken_for_gbk() {
        for (name, bytes) in [
            ("Big5", &b"[00:01.00]\xa9]\xa8\xd3\xad\xb7\xabB\xc1n\xa1A\xaa\xe1\xb8\xa8\xaa\xbe\xa6h\xa4\xd6\xa1C\xc1|\xc0Y\xb1\xe6\xa9\xfa\xa4\xeb\xa1A\xa7C\xc0Y\xab\xe4\xacG\xb6m\r\n"[..]),
            ("Big5, half of it as in GB 2312", &b"[00:01.00]\xa5\xd5\xa4\xe9\xa8\xcc\xa4s\xba\xc9\xa1A\xb6\xc0\xaae\xa4J\xae\xfc\xacy\xa1C\r\n"[..]),
            ("Shift JIS", &b"[00:01.00]\x96\xe9\x82\xcc\x8b\xf3\x82\xc9\x8c\xf5\x82\xe9\x90\xaf\x82\xf0\x8c\xa9\x8f\xe3\x82\xb0\x82\xc4\x81A\x8cN\x82\xcc\x96\xbc\x91O\x82\xf0\x8c\xc4\x82\xf1\x82\xbe\r\n"[..]),
            ("Korean", &b"[00:01.00]\xb3\xaa\xb8\xa6 \xb9\xf6\xb8\xae\xb0\xed \xb0\xa1\xbd\xc3\xb4\xc2 \xb4\xd4\xc0\xba \xbd\xca\xb8\xae\xb5\xb5 \xb8\xf8\xb0\xa1\xbc\xad \xb9\xdf\xba\xb4\xb3\xad\xb4\xd9\r\n"[..]),
            ("Western", &b"[00:01.00]D\xe9j\xe0 vu, o\xf9 es-tu all\xe9\r\n"[..]),
            ("curly quotes", &b"[00:01.00]Don\x92t you know it\x92s gonna be all right\r\n"[..]),
            ("Cyrillic", &b"[00:01.00]\xd1\xfa\xe5\xf8\xfc \xe5\xf9\xb8 \xfd\xf2\xe8\xf5 \xec\xff\xe3\xea\xe8\xf5 \xf4\xf0\xe0\xed\xf6\xf3\xe7\xf1\xea\xe8\xf5 \xe1\xf3\xeb\xee\xea\r\n"[..]),
            ("half a character", &b"[00:01.00]\xc4\xe3\xba"[..]),
        ] {
            assert!(!looks_like_gbk(bytes), "{name}");
            assert_eq!(decode(bytes), None, "{name}");
        }
    }

    #[test]
    fn a_file_that_is_far_too_large_is_left_alone() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("text-large-{}.txt", std::process::id()));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[00:01.00]x\n").unwrap();
        assert!(read(&path).is_some());
        File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_len(MAX_FILE + 1))
            .unwrap();
        assert_eq!(read(&path), None);
        let _ = std::fs::remove_file(&path);
    }
}
