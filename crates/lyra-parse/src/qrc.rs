//! QQ Music's QRC format: a hex string, 3DES in ECB, zlib, then per-syllable
//! timing.
//!
//! The transport returns the lyric as hex text rather than XML, so a caller that
//! only wants to look at the payload has to undo three layers first. The format
//! is worth the trouble because it is the first source this project has that
//! carries per-character timing.
//!
//! The algorithm and the key come from Lyricify-Lyrics-Helper (Apache-2.0,
//! `Decrypter/Qrc/Decrypter.cs`), which in turn follows the format QQ Music
//! itself uses.

use crate::{timing, xml, Line, Lyrics, Meta, ParseError, ParseOptions, Result, Role};
use crate::{Syllable, SyncKind};

/// Whether `text` looks like the encrypted transport form rather than a lyric.
///
/// Encrypted payloads are pure hex of even length, often long; every lyric
/// format this crate accepts has brackets, tags or newlines in it.
pub fn is_encrypted(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.len() < 64 || trimmed.len() % 2 != 0 {
        return false;
    }
    trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Decrypt the transport form: hex, then 3DES-ECB, then zlib.
///
/// A byte-order mark is stripped from the result, because the payload starts
/// with one and every parser here expects to begin at the first line.
pub fn decrypt(text: &str) -> std::result::Result<String, String> {
    let hex = text.trim();
    if hex.is_empty() || hex.len() % 2 != 0 {
        return Err("the payload is not an even-length hex string".to_string());
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    let raw = hex.as_bytes();
    for pair in raw.chunks(2) {
        let high = (pair[0] as char)
            .to_digit(16)
            .ok_or_else(|| "the payload is not hex".to_string())?;
        let low = (pair[1] as char)
            .to_digit(16)
            .ok_or_else(|| "the payload is not hex".to_string())?;
        bytes.push((high * 16 + low) as u8);
    }
    if bytes.len() % 8 != 0 {
        return Err("the ciphertext is not a whole number of blocks".to_string());
    }

    // ECB over the whole buffer, block by block, with QQ's own DES variant.
    // The standard implementation decrypts the same bytes to noise.
    let cipher = crate::qdec::TripleQdes::new(crate::qdec::QQ_KEY, true);
    let mut plain = bytes.clone();
    for block in plain.chunks_mut(8) {
        let Ok(block) = <&mut [u8; 8]>::try_from(block) else {
            return Err("the ciphertext is not a whole number of blocks".to_string());
        };
        cipher.crypt(block);
    }

    let out = crate::inflate(&plain)?;
    let bom = "\u{feff}".as_bytes();
    let body = out.strip_prefix(bom).unwrap_or(&out);
    String::from_utf8(body.to_vec()).map_err(|e| format!("the payload is not UTF-8: {e}"))
}

/// Parse plaintext QRC.
///
/// Each line starts with `[start,duration]` and holds one `text(start,duration)`
/// group per syllable; lines without a prefix still contribute their syllables.
///
/// QRC translations arrive as a separate document, so there is nothing to merge
/// here. The options are accepted so callers can pass one policy.
pub fn parse_with(text: &str, _options: ParseOptions) -> Result<Lyrics> {
    read(text).map(|lyrics| crate::apply_offset(lyrics, None))
}

/// The document as it stands, with its `[offset:]` tag still to be applied.
pub(crate) fn read(text: &str) -> Result<Lyrics> {
    let mut lyrics = Lyrics {
        meta: Meta::default(),
        lines: Vec::new(),
        sync: SyncKind::Syllable,
    };

    // A decrypted payload starts with a byte-order mark, and decrypting gives
    // the XML wrapper rather than the lyric itself, so unwrap that first.
    let text = text.trim_start_matches('\u{feff}');
    let unwrapped = extract_lyric_content(text);
    let text = unwrapped.as_deref().unwrap_or(text);
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        // Metadata lines carry no timing and are not syllables.
        if let Some(tag) = info_tag(line) {
            apply_info(&mut lyrics.meta, tag);
            continue;
        }
        if let Some(parsed) = parse_line(line) {
            lyrics.lines.push(parsed);
        }
    }

    if lyrics.lines.is_empty() {
        return Err(ParseError::new(0, "no timed lines"));
    }
    lyrics.lines.sort_by_key(|line| line.start_ms);
    Ok(lyrics)
}

/// The `ti:Title` of `[ti:Title]`. A colon after the bracket is in the lyric.
fn info_tag(line: &str) -> Option<&str> {
    let (tag, _) = line.strip_prefix('[')?.split_once(']')?;
    tag.contains(':').then_some(tag)
}

fn apply_info(meta: &mut Meta, tag: &str) {
    let Some((key, value)) = tag.split_once(':') else {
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
        "offset" => meta.offset_ms = timing::parse_ms(value).unwrap_or(0),
        _ => {}
    }
}

/// One line: an optional `[start,duration]` prefix, then syllable groups.
fn parse_line(line: &str) -> Option<Line> {
    let (header, body) = match line.strip_prefix('[') {
        Some(rest) => match rest.find(']') {
            Some(close) => {
                let pair = timing::parse_word_pair(&rest[..close])?;
                (Some(pair), &rest[close + 1..])
            }
            None => (None, line),
        },
        None => (None, line),
    };

    // A syllable's text may itself contain a bracket: QQ writes `(` as a timed
    // syllable when the lyric sings one.
    let syllables: Vec<Syllable> = timing::words_before(body, ('(', ')'), timing::parse_word_pair)
        .into_iter()
        .map(|((start, duration), text)| Syllable::new(text, start, duration))
        .collect();
    if syllables.is_empty() && header.is_none() {
        return None;
    }

    let start_ms = header
        .map(|(start, _)| start)
        .or_else(|| syllables.first().map(|s| s.start_ms))
        .unwrap_or(0);
    let end_ms = header
        .map(|(start, duration)| start + i64::from(duration))
        .or_else(|| syllables.last().map(|s| s.end_ms()))
        .unwrap_or(start_ms);

    let text: String = syllables.iter().map(|s| s.text.as_str()).collect();
    Some(Line {
        start_ms,
        end_ms,
        text,
        translation: None,
        romanization: None,
        syllables,
        role: Role::Lead,
        ruby: Vec::new(),
    })
}

/// What a decrypted document has and no other XML lyric does.
pub(crate) const LYRIC_CONTENT: &str = "LyricContent=\"";

/// The `LyricContent` attribute of a decrypted QRC document, if this is one.
///
/// QQ wraps the lyric in `<QrcInfos><LyricInfo><Lyric_1 LyricContent="…"/>`,
/// so a caller that decrypts has to reach one level in before parsing.
///
/// A quote in the lyric is not always escaped, so the attribute ends at the first
/// one that the tag's end or another attribute follows.
pub fn extract_lyric_content(text: &str) -> Option<String> {
    let start = text.find(LYRIC_CONTENT)? + LYRIC_CONTENT.len();
    let rest = &text[start..];
    let mut quotes = rest.match_indices('"').map(|(at, _)| at);
    let end = quotes
        .find(|at| ends_attribute(&rest[at + 1..]))
        .or_else(|| rest.find('"'))?;
    Some(xml::decode_entities(&rest[..end]))
}

/// Whether the tag goes on after a quote, with its end or another attribute.
fn ends_attribute(after: &str) -> bool {
    let rest = after.trim_start();
    let next = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
    rest.starts_with('>') || rest.starts_with("/>") || next.starts_with("=\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\u{feff}[ti:Test]\n[ar:Someone]\n[0,1500]first (0,500)line (500,1000)\n[1500,800]second (1500,800)\n";

    #[test]
    fn reads_per_syllable_timing() {
        let lyrics = parse_with(SAMPLE, ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.lines.len(), 2);
        let first = &lyrics.lines[0];
        assert_eq!(first.start_ms, 0);
        assert_eq!(first.end_ms, 1500);
        assert_eq!(first.text, "first line ");
        assert_eq!(first.syllables.len(), 2);
        assert_eq!(first.syllables[0].text, "first ");
        assert_eq!(first.syllables[0].start_ms, 0);
        assert_eq!(first.syllables[0].dur_ms, 500);
        assert_eq!(first.syllables[1].start_ms, 500);
        assert_eq!(first.syllables[1].dur_ms, 1000);
        assert_eq!(lyrics.sync, SyncKind::Syllable);
    }

    #[test]
    fn keeps_metadata_out_of_the_lines() {
        let lyrics = parse_with(SAMPLE, ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.meta.title.as_deref(), Some("Test"));
        assert_eq!(lyrics.meta.artist.as_deref(), Some("Someone"));
        assert!(lyrics.lines.iter().all(|line| !line.text.contains("[ti:")));
    }

    #[test]
    fn a_line_without_a_prefix_takes_its_first_syllable() {
        let lyrics = parse_with("[x](1000,200)(1200,300)", ParseOptions::default());
        // A junk prefix is not a pair, so the whole line is the body.
        assert!(lyrics.is_err(), "a line with no usable timing is rejected");

        let lyrics = parse_with("(1000,200)(1200,300)", ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.lines[0].start_ms, 1000);
        assert_eq!(lyrics.lines[0].end_ms, 1500);
    }

    #[test]
    fn text_between_groups_is_kept() {
        let lyrics =
            parse_with("[0,1000]a(0,300)b(300,700)", ParseOptions::default()).expect("parses");
        let line = &lyrics.lines[0];
        assert_eq!(line.syllables.len(), 2);
        assert_eq!(line.syllables[0].text, "a");
        assert_eq!(line.syllables[1].text, "b");
    }

    #[test]
    fn a_parenthesis_sung_as_its_own_syllable_is_text() {
        // QQ writes a sung "(" as `(6300,525)(`, which naively reads as a group.
        let line = "[0,1000]a(0,100)((200,100)b(300,700)";
        let lyrics = parse_with(line, ParseOptions::default()).expect("parses");
        let syllables = &lyrics.lines[0].syllables;
        assert_eq!(syllables.len(), 3);
        assert_eq!(syllables[0].text, "a");
        assert_eq!(syllables[1].text, "(");
        assert_eq!(syllables[1].start_ms, 200);
        assert_eq!(syllables[2].text, "b");
    }

    #[test]
    fn brackets_that_are_not_timing_stay_in_the_words() {
        let words = |line: &str| -> Vec<String> {
            let lyrics = parse_with(line, ParseOptions::default()).expect("parses");
            let syllables = &lyrics.lines[0].syllables;
            syllables.iter().map(|s| s.text.clone()).collect()
        };
        assert_eq!(words("[0,900](Ooh)(0,900)"), ["(Ooh)"]);
        assert_eq!(
            words("[0,900]oh (0,400)(yeah) (400,500)"),
            ["oh ", "(yeah) "]
        );
        // Each bracket timed on its own.
        assert_eq!(
            words("[0,900]((0,100)Ooh(100,700))(800,100)"),
            ["(", "Ooh", ")"]
        );
    }

    #[test]
    fn a_colon_in_the_words_is_not_metadata() {
        let text = "[ti:Test]\n\
                    [0,1000]Time: (0,500)now(500,500)\n\
                    [1000,900]A:(1000,400)yes(1400,500)\n";
        let lyrics = parse_with(text, ParseOptions::default()).expect("parses");
        let lines: Vec<&str> = lyrics.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(lines, ["Time: now", "A:yes"]);
        assert_eq!(lyrics.meta.title.as_deref(), Some("Test"));
    }

    #[test]
    fn a_quote_in_the_words_does_not_end_the_document() {
        let doc = "<QrcInfos><LyricInfo><Lyric_1 LyricType=\"1\" LyricContent=\"\
                   [0,1000]say (0,500)\"hi\" (500,500)\n\
                   [1000,1000]\"bye\"(1000,500) now(1500,500)\n\
                   \" Extra=\"1\"/></LyricInfo></QrcInfos>";
        let lyrics = parse_with(doc, ParseOptions::default()).expect("parses");
        let lines: Vec<&str> = lyrics.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(lines, ["say \"hi\" ", "\"bye\" now"]);
        let content = extract_lyric_content(doc).expect("is a QRC document");
        assert!(content.ends_with("now(1500,500)\n"), "{content}");

        // Where no quote looks like the end, the first one is.
        let odd = extract_lyric_content("<Lyric_1 LyricContent=\"a &amp; b\" ?>");
        assert_eq!(odd.as_deref(), Some("a & b"));
    }

    #[test]
    fn a_decrypted_document_is_unwrapped_before_parsing() {
        let doc = "<QrcInfos><LyricInfo><Lyric_1 LyricType=\"1\" LyricContent=\"[0,1000]a(0,400)b(400,600)\"/></LyricInfo></QrcInfos>";
        let lyrics = parse_with(doc, ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.lines.len(), 1);
        assert_eq!(lyrics.lines[0].syllables.len(), 2);
    }
    #[test]
    fn empty_documents_are_an_error() {
        assert!(parse_with("", ParseOptions::default()).is_err());
        assert!(parse_with("[ti:x]\n", ParseOptions::default()).is_err());
    }

    #[test]
    fn encrypted_payloads_are_recognised() {
        let hex = "0011223344556677";
        assert!(!is_encrypted(hex), "too short to be a lyric");
        assert!(!is_encrypted("[0,100]a(0,100)"));
        assert!(is_encrypted(&"ab".repeat(64)));
        assert!(!is_encrypted(&"a".repeat(63)), "odd length");
        assert!(!is_encrypted(&"zz".repeat(64)), "not hex");
    }

    #[test]
    fn decryption_undoes_hex_3des_and_zlib() {
        // Build a payload the way the transport does, then read it back.
        let plain = format!("\u{feff}{SAMPLE}");
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, plain.as_bytes()).expect("compresses");
        let compressed = encoder.finish().expect("finishes");
        assert_eq!(compressed.len() % 8, 0, "zlib output here is block aligned");

        let cipher = crate::qdec::TripleQdes::new(crate::qdec::QQ_KEY, false);
        let mut encrypted = compressed.clone();
        for block in encrypted.chunks_mut(8) {
            let block: &mut [u8; 8] = block.try_into().unwrap();
            cipher.crypt(block);
        }
        let hex: String = encrypted.iter().fold(String::new(), |mut out, byte| {
            use std::fmt::Write;
            let _ = write!(out, "{byte:02x}");
            out
        });

        let decrypted = decrypt(&hex).expect("decrypts");
        assert_eq!(
            decrypted, SAMPLE,
            "the BOM is stripped and the text survives"
        );
    }

    #[test]
    fn detection_picks_qrc_over_the_other_formats() {
        use crate::{detect, Format};
        let qrc = "[ti:x]\n[0,1500]a(0,500)b(500,1000)\n[1500,800]c(1500,800)\n";
        assert_eq!(detect(qrc), Format::Qrc);
        assert!(Format::Qrc.is_supported());

        // A Lyricify line starts with a bare preset number, not a pair.
        assert_eq!(
            detect("[0]hello (0,500)\n[1]there (500,400)\n"),
            Format::LyricifySyllable
        );
        assert_eq!(detect("[00:01.00]hello\n[00:02.00]world\n"), Format::Lrc);
    }
    #[test]
    fn junk_is_refused_rather_than_guessed() {
        assert!(decrypt("abc").is_err(), "odd length");
        assert!(decrypt(&"zz".repeat(8)).is_err(), "not hex");
        assert!(
            decrypt(&"00".repeat(8)).is_err(),
            "decrypts to nothing zlib can read"
        );
    }
}
