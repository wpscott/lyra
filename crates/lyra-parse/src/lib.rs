//! Format detection and a single entry point for every supported lyric format.
//!
//! Supported today: LRC, enhanced LRC (word timing), Lyricify Syllable and
//! Lyricify Lines, QRC and TTML. TTML is detected so callers can report "unsupported" instead
//! of misparsing an Apple Music file as LRC.

#![forbid(unsafe_code)]

pub mod krc;
pub mod lrc;
pub mod lyricify;
mod qdec;
pub mod qrc;
pub mod ruby;
pub mod ttml;
pub mod yrc;

pub use lyra_model::{Cursor, Issue, Line, Lyrics, Meta, Role, Syllable, SyncKind};

use std::fmt;

/// A lyric container format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Lrc,
    Krc,
    Yrc,
    Qrc,
    LyricifySyllable,
    LyricifyLines,
    Ttml,
    Unknown,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Lrc => "lrc",
            Format::Krc => "krc",
            Format::Yrc => "yrc",
            Format::Qrc => "qrc",
            Format::LyricifySyllable => "lyricify-syllable",
            Format::LyricifyLines => "lyricify-lines",
            Format::Ttml => "ttml",
            Format::Unknown => "unknown",
        }
    }

    pub fn is_supported(self) -> bool {
        matches!(
            self,
            Format::Lrc
                | Format::Krc
                | Format::Yrc
                | Format::Qrc
                | Format::Ttml
                | Format::LyricifySyllable
                | Format::LyricifyLines
        )
    }
}

/// A parse failure, with the 1-based source line when one applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl ParseError {
    pub fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "line {}: {}", self.line, self.message)
        } else {
            write!(f, "{}", self.message)
        }
    }
}

impl std::error::Error for ParseError {}

pub type Result<T> = std::result::Result<T, ParseError>;

/// Guess the format from the document's shape.
/// How a document is parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseOptions {
    /// Attach a bilingual follower to the line before it.
    ///
    /// LRC and Lyricify Lines mark the translation with the same start time as
    /// the original; Lyricify Syllable writes it as a text-only line after the
    /// timed one. With this off, both lines stay on the timeline.
    pub merge_translations: bool,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            merge_translations: true,
        }
    }
}

pub fn detect(text: &str) -> Format {
    let text = text.trim_start_matches('\u{feff}');
    let head = text.trim_start();
    if head.starts_with("<?xml") || head.starts_with("<tt") || head.starts_with("<TT") {
        return Format::Ttml;
    }

    let mut lrc_lines = 0usize;
    let mut syllable_lines = 0usize;
    let mut range_lines = 0usize;
    let mut qrc_lines = 0usize;
    let mut krc_lines = 0usize;
    let mut yrc_lines = 0usize;

    for line in text.lines().take(200) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[type:") {
            return Format::LyricifyLines;
        }
        if let Some(inner) = bracket_at_start(line) {
            // QRC prefixes each line with `[start,duration]`, which no other
            // format here uses.
            // YRC prefixes each line with `[start,duration]` and writes
            // `(start,duration,0)` word groups.
            if line.contains("](") && inner.contains(',') {
                yrc_lines += 1;
                continue;
            }
            // KRC prefixes each line with `[start,duration]` and then writes
            // `<offset,duration,0>` groups.
            if line.contains('<') && inner.contains(',') {
                krc_lines += 1;
                continue;
            }
            if inner.contains(',')
                && inner.split_once(',').map(|(a, b)| {
                    !a.trim().is_empty()
                        && !b.trim().is_empty()
                        && a.trim().bytes().all(|c| c.is_ascii_digit())
                        && b.trim().bytes().all(|c| c.is_ascii_digit())
                }) == Some(true)
            {
                qrc_lines += 1;
                continue;
            }
            if lyricify::parse_pair(inner).is_some() {
                range_lines += 1;
                continue;
            }
            let preset_like = !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit());
            if preset_like {
                if has_pair(line) {
                    syllable_lines += 1;
                }
                continue;
            }
            if lrc::parse_time_ms(inner).is_some() {
                lrc_lines += 1;
                continue;
            }
        }
        if has_pair(line) {
            syllable_lines += 1;
        }
    }

    if yrc_lines > 0 && yrc_lines >= krc_lines && yrc_lines >= lrc_lines {
        Format::Yrc
    } else if krc_lines > 0 && krc_lines >= qrc_lines && krc_lines >= lrc_lines {
        Format::Krc
    } else if qrc_lines > 0 && qrc_lines >= lrc_lines {
        Format::Qrc
    } else if range_lines > 0 && range_lines >= lrc_lines {
        Format::LyricifyLines
    } else if syllable_lines > 0 && syllable_lines >= lrc_lines {
        Format::LyricifySyllable
    } else if lrc_lines > 0 {
        Format::Lrc
    } else {
        Format::Unknown
    }
}

fn bracket_at_start(s: &str) -> Option<&str> {
    if !s.starts_with('[') {
        return None;
    }
    let close = s.find(']')?;
    Some(&s[1..close])
}

fn has_pair(s: &str) -> bool {
    let mut from = 0usize;
    while let Some(open_rel) = s[from..].find('(') {
        let open = from + open_rel;
        let Some(close_rel) = s[open..].find(')') else {
            return false;
        };
        let close = open + close_rel;
        if lyricify::parse_pair(&s[open + 1..close]).is_some() {
            return true;
        }
        from = open + 1;
    }
    false
}

/// Detect the format and parse it.
pub fn parse(text: &str) -> Result<Lyrics> {
    parse_with(text, detect(text))
}

/// Parse using a known format.
pub fn parse_with(text: &str, format: Format) -> Result<Lyrics> {
    parse_with_options(text, format, ParseOptions::default())
}

/// Parse using a known format and explicit options.
pub fn parse_with_options(text: &str, format: Format, options: ParseOptions) -> Result<Lyrics> {
    let mut lyrics = match format {
        Format::Lrc => lrc::parse_with_options(text, None, options),
        Format::Krc => krc::parse_with(text, options),
        Format::Yrc => yrc::parse_with(text, options),
        Format::Qrc => qrc::parse_with(text, options),
        Format::LyricifySyllable => lyricify::parse_syllable_with(text, options),
        Format::LyricifyLines => lyricify::parse_lines_with(text, options),
        Format::Ttml => ttml::parse_with(text, options),
        Format::Unknown => Err(ParseError::new(0, "unrecognised lyric format")),
    }?;
    apply_ruby(&mut lyrics);
    Ok(lyrics)
}

/// Fill `Line::ruby` from the three furigana spellings and drop the markers
/// from the visible text.
///
/// For a syllable line the loop rebuilds each fragment and its text, so the
/// karaoke timing keeps matching the characters that remain.
fn apply_ruby(lyrics: &mut Lyrics) {
    for line in &mut lyrics.lines {
        if line.syllables.is_empty() {
            let (text, ruby) = ruby::extract(&line.text);
            line.text = text;
            line.ruby = ruby;
            continue;
        }
        let mut offset = 0;
        let mut combined = Vec::new();
        for syllable in &mut line.syllables {
            let (text, mut ruby) = ruby::extract(&syllable.text);
            for item in &mut ruby {
                item.start += offset;
            }
            offset += text.chars().count();
            syllable.text = text;
            combined.append(&mut ruby);
        }
        line.text = line.syllables.iter().map(|s| s.text.as_str()).collect();
        line.ruby = combined;
    }
}

/// Parse with a manual offset that overrides the `[offset:]` tag.
pub fn parse_with_offset(text: &str, offset_ms: i64) -> Result<Lyrics> {
    parse_with_offset_options(text, offset_ms, ParseOptions::default())
}

/// Parse with a manual offset and explicit options.
pub fn parse_with_offset_options(
    text: &str,
    offset_ms: i64,
    options: ParseOptions,
) -> Result<Lyrics> {
    match detect(text) {
        Format::Lrc => lrc::parse_with_options(text, Some(offset_ms), options),
        other => parse_with_options(text, other, options),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LRC: &str = "[ti:Cruel Summer]\n[ar:Taylor Swift]\n[00:05.84]Fever dream high\n[00:08.30]You know that I caught it\n";

    const SYLLABLE: &str = "[4]Hate (14872,393)to (15265,190)give (15455,262)\n[4]How's (18424,327)the (18751,185)castle\n";

    const LINES: &str = "[type:LyricifyLines]\n[5841,8298]Fever dream high\n[8298,11511]You know that I caught it\n";

    const TTML: &str = r#"<?xml version="1.0" encoding="utf-8"?><tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="1.000" end="2.000">hello</p></div></body></tt>"#;

    #[test]
    fn detects_each_format() {
        assert_eq!(detect(LRC), Format::Lrc);
        assert_eq!(detect(SYLLABLE), Format::LyricifySyllable);
        assert_eq!(detect(LINES), Format::LyricifyLines);
        assert_eq!(detect(TTML), Format::Ttml);
        assert_eq!(detect("just some words"), Format::Unknown);
        assert_eq!(detect(""), Format::Unknown);
    }

    #[test]
    fn parses_through_dispatch() {
        let lyrics = parse(LRC).unwrap();
        assert_eq!(lyrics.len(), 2);
        assert_eq!(lyrics.meta.artist.as_deref(), Some("Taylor Swift"));

        let lyrics = parse(SYLLABLE).unwrap();
        assert_eq!(lyrics.sync, SyncKind::Syllable);
        assert_eq!(lyrics.lines[0].syllables.len(), 3);

        let lyrics = parse(LINES).unwrap();
        assert_eq!(lyrics.lines[1].start_ms, 8298);
    }

    #[test]
    fn ttml_is_detected_and_parsed() {
        assert_eq!(detect(TTML), Format::Ttml);
        let lyrics = parse(TTML).expect("parses");
        assert_eq!(lyrics.lines[0].text, "hello");
        assert_eq!(lyrics.lines[0].start_ms, 1000);
    }
    #[test]
    fn unknown_input_is_an_error() {
        assert!(parse("nothing here").is_err());
    }

    #[test]
    fn offset_override_shifts_lrc() {
        // Override wins over the file, and a negative offset delays the lyrics.
        let lyrics = parse_with_offset(LRC, -1000).unwrap();
        assert_eq!(lyrics.lines[0].start_ms, 5840 + 1000);
    }

    #[test]
    fn detection_does_not_mistake_lyrics_for_formats() {
        // Parentheses that are not timing pairs must not flip the format.
        let text = "[00:01.00]hello (world)\n[00:02.00]again (1,2,3)\n";
        assert_eq!(detect(text), Format::Lrc);
    }

    #[test]
    fn arbitrary_input_never_panics() {
        let mut state: u64 = 0x1234_5678_9abc_def0;
        let alphabet: Vec<char> = "[](),<>.:-0123456789 \tabc\u{4e2d}\n".chars().collect();
        for _ in 0..3000 {
            let mut s = String::new();
            for _ in 0..64 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                s.push(alphabet[(state % alphabet.len() as u64) as usize]);
            }
            let _ = parse(&s);
        }
    }

    const BILINGUAL: &str = "[ti:Bilingual]\n[00:10.00]Hold the line\n[00:10.00]守住这条线\n[00:14.00]And let it go\n[00:14.00]然后放手\n";

    #[test]
    fn merges_a_bilingual_lrc_pair() {
        let lyrics = parse(BILINGUAL).expect("parses");
        assert_eq!(lyrics.lines.len(), 2, "the translation leaves the timeline");
        assert_eq!(lyrics.lines[0].text, "Hold the line");
        assert_eq!(lyrics.lines[0].translation.as_deref(), Some("守住这条线"));
        assert_eq!(lyrics.lines[1].translation.as_deref(), Some("然后放手"));
        // The surviving line runs until the next distinct start.
        assert!(lyrics.lines[0].end_ms > lyrics.lines[0].start_ms);
    }

    #[test]
    fn keeps_both_lines_when_merging_is_off() {
        let options = ParseOptions {
            merge_translations: false,
        };
        let lyrics = parse_with_options(BILINGUAL, Format::Lrc, options).expect("parses");
        assert_eq!(lyrics.lines.len(), 4);
        assert!(lyrics.lines.iter().all(|line| line.translation.is_none()));
    }

    #[test]
    fn syllable_translation_follows_its_line() {
        let text =
            "[4]Hold (1000,400)the (1400,300)line\n守住这条线\n[4]And (3000,300)let (3300,300)go\n";
        let lyrics = parse_with(text, Format::LyricifySyllable).expect("parses");
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].translation.as_deref(), Some("守住这条线"));
        assert!(lyrics.lines[1].translation.is_none());
    }

    #[test]
    fn enhanced_lrc_keeps_its_word_timing_alongside_a_translation() {
        let text = "[00:10.00]<00:10.00>Hold <00:10.40>the <00:10.70>line\n[00:10.00]守住这条线\n";
        let lyrics = parse(text).expect("parses");
        assert_eq!(lyrics.lines.len(), 1);
        assert!(
            lyrics.lines[0].is_syllable_synced(),
            "word tags survive the merge"
        );
        assert_eq!(lyrics.lines[0].translation.as_deref(), Some("守住这条线"));
    }
}
