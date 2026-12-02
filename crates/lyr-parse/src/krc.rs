//! KuGou's KRC: base64, a four-byte header, an XOR obfuscation, zlib, and
//! per-character timing inside each line.
//!
//! ```text
//! [start,duration]<offset,duration,0>字<offset,duration,0>字…
//! ```
//!
//! Much easier than QQ's QRC — there is no DES here, just an XOR against a fixed
//! key — which is why the format appears in so many tools. The decode follows
//! Lyricify-Lyrics-Helper's `Decrypter/Krc` (Apache-2.0).

use crate::{Line, Lyrics, Meta, ParseError, ParseOptions, Result, Role, Syllable, SyncKind};

/// The XOR key, as published by the same tools.
const KEY: [u8; 16] = [
    0x40, 0x47, 0x61, 0x77, 0x5e, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2d, 0xce, 0xd2, 0x6e, 0x69,
];

/// Whether `text` looks like a KRC payload rather than a lyric.
pub fn is_encrypted(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.len() > 32
        && !trimmed.contains('[')
        && !trimmed.contains('\n')
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
}

/// Decode the transport form: base64, drop the header, XOR, inflate.
pub fn decrypt(encoded: &str) -> std::result::Result<String, String> {
    let mut data =
        base64_decode(encoded.trim()).ok_or_else(|| "the payload is not base64".to_string())?;
    if data.len() <= 4 {
        return Err("the payload is too short to be KRC".to_string());
    }
    data.drain(..4);
    for (index, byte) in data.iter_mut().enumerate() {
        *byte ^= KEY[index % KEY.len()];
    }

    let mut reader = flate2::read::ZlibDecoder::new(&data[..]);
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut reader, &mut out)
        .map_err(|e| format!("the payload is not zlib data: {e}"))?;
    let text = String::from_utf8(out).map_err(|e| format!("the payload is not UTF-8: {e}"))?;
    // Some payloads start with a marker byte and some do not; only drop it when
    // what follows is not already the document.
    if text.starts_with('[') {
        return Ok(text);
    }
    Ok(text.chars().skip(1).collect())
}

/// Parse plaintext KRC.
pub fn parse_with(text: &str, _options: ParseOptions) -> Result<Lyrics> {
    let mut lyrics = Lyrics {
        meta: Meta::default(),
        lines: Vec::new(),
        sync: SyncKind::Syllable,
    };

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(meta_line) = line.strip_prefix('[') {
            if let Some(close) = meta_line.find(']') {
                let inner = &meta_line[..close];
                if inner.contains(':') {
                    apply_info(&mut lyrics.meta, inner);
                    continue;
                }
            }
        }
        if let Some(parsed) = parse_line(line) {
            if !parsed.text.trim().is_empty() || !parsed.syllables.is_empty() {
                lyrics.lines.push(parsed);
            }
        }
    }

    if lyrics.lines.is_empty() {
        return Err(ParseError::new(0, "no timed lines"));
    }
    lyrics.lines.sort_by_key(|line| line.start_ms);
    Ok(lyrics)
}

fn apply_info(meta: &mut Meta, inner: &str) {
    let Some((key, value)) = inner.split_once(':') else {
        return;
    };
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    match key.trim().to_ascii_lowercase().as_str() {
        "ti" => meta.title = Some(value.to_string()),
        "ar" => meta.artist = Some(value.to_string()),
        "al" => meta.album = Some(value.to_string()),
        "by" => meta.by = Some(value.to_string()),
        "offset" => meta.offset_ms = value.parse().unwrap_or(0),
        _ => {}
    }
}

/// `[start,duration]` followed by `<offset,duration,0>text` groups.
fn parse_line(line: &str) -> Option<Line> {
    let rest = line.strip_prefix('[')?;
    let close = rest.find(']')?;
    let header = &rest[..close];
    let (start, _duration) = parse_pair(header)?;
    let body = &rest[close + 1..];

    let mut syllables = Vec::new();
    let mut cursor = 0usize;
    while let Some(open_rel) = body[cursor..].find('<') {
        let open = cursor + open_rel;
        let Some(close_rel) = body[open..].find('>') else {
            break;
        };
        let close = open + close_rel;
        let Some((offset, duration)) = parse_offset(&body[open + 1..close]) else {
            cursor = close + 1;
            continue;
        };
        // The text runs to the next group.
        let text_start = close + 1;
        let text_end = body[text_start..]
            .find('<')
            .map(|rel| text_start + rel)
            .unwrap_or(body.len());
        syllables.push(Syllable {
            start_ms: start + offset,
            dur_ms: duration.min(u32::MAX as i64) as u32,
            text: body[text_start..text_end].to_string(),
        });
        cursor = text_end;
    }

    let text: String = syllables.iter().map(|s| s.text.as_str()).collect();
    let end_ms = syllables
        .last()
        .map(|s| s.start_ms + s.dur_ms as i64)
        .unwrap_or(start);
    Some(Line {
        start_ms: start,
        end_ms,
        text,
        translation: None,
        romanization: None,
        syllables,
        role: Role::Lead,
        ruby: Vec::new(),
    })
}

fn parse_pair(input: &str) -> Option<(i64, i64)> {
    let (a, b) = input.split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// `<offset,duration,0>` — the third field is a marker.
fn parse_offset(input: &str) -> Option<(i64, i64)> {
    let mut parts = input.split(',');
    let offset: i64 = parts.next()?.trim().parse().ok()?;
    let duration: i64 = parts.next()?.trim().parse().ok()?;
    if duration < 0 {
        return None;
    }
    Some((offset, duration))
}

/// Standard base64, which is how KuGou ships the payload.
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut lookup = [255u8; 256];
    for (index, byte) in TABLE.iter().enumerate() {
        lookup[*byte as usize] = index as u8;
    }

    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut accumulator: u32 = 0;
    let mut bits = 0u32;
    for byte in input.bytes() {
        if byte == b'=' || byte.is_ascii_whitespace() {
            continue;
        }
        let value = lookup[byte as usize];
        if value == 255 {
            return None;
        }
        accumulator = (accumulator << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((accumulator >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[ti:Test]\n[ar:Someone]\n[0,1500]<0,500,0>一<500,500,0>步<1000,500,0>成诗\n[1500,800]<0,800,0>二\n";

    #[test]
    fn reads_per_character_timing() {
        let lyrics = parse_with(SAMPLE, ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.lines.len(), 2);
        let first = &lyrics.lines[0];
        assert_eq!(first.start_ms, 0);
        assert_eq!(first.text, "一步成诗");
        assert_eq!(first.syllables.len(), 3);
        assert_eq!(first.syllables[0].start_ms, 0);
        assert_eq!(first.syllables[1].start_ms, 500);
        assert_eq!(first.syllables[2].start_ms, 1000);
        assert_eq!(first.syllables[2].dur_ms, 500);
        assert_eq!(lyrics.sync, SyncKind::Syllable);
    }

    #[test]
    fn line_starts_are_added_to_syllable_offsets() {
        let lyrics = parse_with(SAMPLE, ParseOptions::default()).expect("parses");
        let second = &lyrics.lines[1];
        assert_eq!(second.start_ms, 1500);
        assert_eq!(second.syllables[0].start_ms, 1500);
        assert_eq!(second.end_ms, 2300);
    }

    #[test]
    fn metadata_stays_out_of_the_timeline() {
        let lyrics = parse_with(SAMPLE, ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.meta.title.as_deref(), Some("Test"));
        assert_eq!(lyrics.meta.artist.as_deref(), Some("Someone"));
    }

    #[test]
    fn a_document_without_lines_is_an_error() {
        assert!(parse_with("[ti:x]\n", ParseOptions::default()).is_err());
        assert!(parse_with("", ParseOptions::default()).is_err());
    }

    #[test]
    fn encrypted_payloads_are_recognised() {
        assert!(is_encrypted("aGVsbG8gd29ybGQgdGhpcyBpcyBhIHBheWxvYWQ="));
        assert!(!is_encrypted("[0,100]<0,100,0>x"));
        assert!(!is_encrypted("short"));
    }

    #[test]
    fn decryption_undoes_base64_xor_and_zlib() {
        // Build a payload the way KuGou does, then read it back.
        let mut plain = String::from("\u{feff}");
        plain.push_str(SAMPLE);
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, plain.as_bytes()).expect("compresses");
        let compressed = encoder.finish().expect("finishes");

        let mut payload = vec![b'k', b'r', b'c', b'1'];
        for (index, byte) in compressed.iter().enumerate() {
            payload.push(byte ^ KEY[index % KEY.len()]);
        }
        let encoded = base64_encode(&payload);

        let decoded = decrypt(&encoded).expect("decrypts");
        assert!(
            decoded.contains("[ti:Test]"),
            "the document survives: {decoded:.40}"
        );
        assert!(
            decoded.starts_with("[ti:Test]"),
            "the marker character is dropped"
        );
    }

    #[test]
    fn junk_is_refused() {
        assert!(decrypt("not base64 at all").is_err());
        assert!(decrypt("aGVsbG8=").is_err(), "too short after the header");
    }

    fn base64_encode(input: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in input.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
            out.push(TABLE[(n >> 18) as usize & 63] as char);
            out.push(TABLE[(n >> 12) as usize & 63] as char);
            out.push(if chunk.len() > 1 {
                TABLE[(n >> 6) as usize & 63] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[n as usize & 63] as char
            } else {
                '='
            });
        }
        out
    }
}
