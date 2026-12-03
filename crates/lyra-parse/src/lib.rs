//! Format detection and a single entry point for every supported lyric format.
//!
//! Supported today: LRC, enhanced LRC (word timing), Lyricify Syllable and
//! Lyricify Lines, QRC, KRC, YRC and TTML.

#![forbid(unsafe_code)]

pub mod krc;
pub mod lrc;
pub mod lyricify;
mod qdec;
pub mod qrc;
pub mod ruby;
mod timing;
pub mod ttml;
mod xml;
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

/// How a document is parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseOptions {
    /// Attach a translation, and a romanisation beside it, to the line before it.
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

/// Guess the format from the document's shape.
pub fn detect(text: &str) -> Format {
    let text = text.trim_start_matches('\u{feff}');
    let head = text.trim_start();
    // A decrypted QRC document is XML, as TTML is.
    if head.starts_with('<') && head.contains(qrc::LYRIC_CONTENT) {
        return Format::Qrc;
    }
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
            // YRC, KRC, QRC and Lyricify Lines all start a line with two numbers.
            // YRC then writes `(start,duration,0)` before each word.
            if yrc::is_timed_line(line) {
                yrc_lines += 1;
                continue;
            }
            // KRC writes `<offset,duration,0>` before each word.
            if krc::is_timed_line(line) {
                krc_lines += 1;
                continue;
            }
            // QRC writes `(start,duration)` after each word, Lyricify Lines
            // nothing but the words.
            if timing::parse_pair(inner).is_some() {
                if has_pair(line) {
                    qrc_lines += 1;
                } else {
                    range_lines += 1;
                }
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

    if yrc_lines > 0 && yrc_lines >= krc_lines && yrc_lines >= qrc_lines && yrc_lines >= lrc_lines {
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
    !timing::groups(s, ('(', ')'), timing::parse_word_pair).is_empty()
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
    parse_shifted(text, format, None, options)
}

fn parse_shifted(
    text: &str,
    format: Format,
    manual_ms: Option<i64>,
    options: ParseOptions,
) -> Result<Lyrics> {
    let mut lyrics = match format {
        // LRC works its offset into the lines as it builds them.
        Format::Lrc => lrc::parse_with_options(text, manual_ms, options)?,
        Format::Krc => apply_offset(krc::read(text)?, manual_ms),
        Format::Yrc => apply_offset(yrc::parse_with(text, options)?, manual_ms),
        Format::Qrc => apply_offset(qrc::read(text)?, manual_ms),
        Format::LyricifySyllable => {
            apply_offset(lyricify::read_syllable(text, options)?, manual_ms)
        }
        Format::LyricifyLines => apply_offset(lyricify::read_lines(text, options)?, manual_ms),
        Format::Ttml => apply_offset(ttml::parse_with(text, options)?, manual_ms),
        Format::Unknown => return Err(ParseError::new(0, "unrecognised lyric format")),
    };
    apply_ruby(&mut lyrics);
    Ok(lyrics)
}

/// No lyric is larger than this, while a small payload can unpack to gigabytes.
const MAX_INFLATED: usize = 8 * 1024 * 1024;

/// Unpack the zlib data in KRC and QRC.
pub(crate) fn inflate(data: &[u8]) -> std::result::Result<Vec<u8>, String> {
    let reader = flate2::read::ZlibDecoder::new(data);
    let mut reader = std::io::Read::take(reader, MAX_INFLATED as u64 + 1);
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut reader, &mut out)
        .map_err(|e| format!("the payload is not zlib data: {e}"))?;
    if out.len() > MAX_INFLATED {
        return Err("the payload is too large to be a lyric".to_string());
    }
    Ok(out)
}

/// Move every time by the manual offset, or else by the `[offset:]` tag.
///
/// A positive offset makes the lyrics come sooner, in every format. Times are cut
/// at zero, because nothing before the start of the track can be reached.
pub(crate) fn apply_offset(mut lyrics: Lyrics, manual_ms: Option<i64>) -> Lyrics {
    let offset = manual_ms
        .unwrap_or(lyrics.meta.offset_ms)
        .clamp(-timing::MAX_MS, timing::MAX_MS);
    lyrics.meta.offset_ms = offset;
    if offset == 0 {
        return lyrics;
    }
    let shift = |ms: i64| (ms - offset).max(0);
    for line in &mut lyrics.lines {
        line.start_ms = shift(line.start_ms);
        line.end_ms = shift(line.end_ms);
        for syllable in &mut line.syllables {
            let end = shift(syllable.end_ms());
            syllable.start_ms = shift(syllable.start_ms);
            syllable.dur_ms = (end - syllable.start_ms) as u32;
        }
    }
    lyrics
}

/// How many lines at one time are joined. A file without real times has all of
/// its lines there, and the translation is a single row.
const MAX_JOINED: usize = 3;

/// What a file writes under a line, as `(translation, romanisation)`.
///
/// One line is the translation. Of several, the last one in Latin letters is the
/// romanisation and the others together are the translation.
pub(crate) fn split_followers(followers: &[String]) -> (Option<String>, Option<String>) {
    let mut followers: Vec<&str> = followers
        .iter()
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
        .take(MAX_JOINED + 1)
        .collect();
    let mut romanization = None;
    if followers.len() > 1 {
        if let Some(index) = followers.iter().rposition(|text| is_latin(text)) {
            romanization = Some(followers.remove(index).to_string());
        }
    }
    followers.truncate(MAX_JOINED);
    let translation = (!followers.is_empty()).then(|| followers.join(" / "));
    (translation, romanization)
}

/// Whether the letters in `text`, if it has any, are all Latin ones.
fn is_latin(text: &str) -> bool {
    let mut letters = text.chars().filter(|c| c.is_alphabetic()).peekable();
    letters.peek().is_some()
        && letters.all(|c| c < '\u{250}' || matches!(c, '\u{1e00}'..='\u{1eff}'))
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
    parse_shifted(text, detect(text), Some(offset_ms), options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_that_unpacks_to_more_than_a_lyric_is_refused() {
        let pack = |size: usize| {
            let level = flate2::Compression::fast();
            let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), level);
            std::io::Write::write_all(&mut encoder, &vec![b'x'; size]).expect("compresses");
            encoder.finish().expect("finishes")
        };
        let unpacked = inflate(&pack(MAX_INFLATED)).expect("just fits");
        assert_eq!(unpacked.len(), MAX_INFLATED);
        assert!(inflate(&pack(MAX_INFLATED + 1)).is_err());
        assert!(inflate(b"not zlib").is_err());
    }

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
    fn a_word_sung_in_brackets_does_not_turn_qrc_into_yrc() {
        // Read as YRC, each word would lose the text before its first bracket.
        let text = "[0,1000]Hel(0,500)lo(500,500)\n\
                    [1000,1000]wor(1000,500)ld(1500,500)\n\
                    [2000,1000](Ooh)(2000,1000)\n\
                    [3000,1000](1,2,3)(3000,1000)\n";
        assert_eq!(detect(text), Format::Qrc);
        let lyrics = parse(text).expect("parses");
        let lines: Vec<&str> = lyrics.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(lines, ["Hello", "world", "(Ooh)", "(1,2,3)"]);

        // The real thing is still recognised, credits and all.
        let text = "{\"t\":0,\"c\":[]}\n\
                    [0,1000](0,500,0)Hel(500,500,0)lo\n\
                    [1000,1000](1000,1000,0)world\n";
        assert_eq!(detect(text), Format::Yrc);
        assert_eq!(parse(text).expect("parses").lines[0].text, "Hello");
    }

    #[test]
    fn a_title_in_chinese_quotes_stays_in_the_lyric() {
        let text = "[00:01.00]电影《不能说的秘密》主题曲\n[00:03.00]君《きみ》の名は\n";
        let lyrics = parse(text).expect("parses");
        assert_eq!(lyrics.lines[0].text, "电影《不能说的秘密》主题曲");
        assert!(lyrics.lines[0].ruby.is_empty());
        assert_eq!(lyrics.lines[1].text, "君の名は");
        assert_eq!(lyrics.lines[1].ruby[0].reading, "きみ");
    }

    #[test]
    fn detection_looks_past_the_line_header() {
        // Lyricify Lines without its `[type:]` header starts like QRC and KRC.
        let text = "[0,1000]first line\n[1000,2000]I <3 you\n";
        assert_eq!(detect(text), Format::LyricifyLines);
        let lyrics = parse(text).expect("parses");
        assert_eq!(lyrics.lines[0].text, "first line");
        assert_eq!(lyrics.lines[1].text, "I <3 you");

        // A decrypted QRC document is XML, as TTML is.
        let text = "<?xml version=\"1.0\"?><QrcInfos><LyricInfo><Lyric_1 \
                    LyricContent=\"[0,1000]a(0,400)b(400,600)\"/></LyricInfo></QrcInfos>";
        assert_eq!(detect(text), Format::Qrc);
        assert_eq!(parse(text).expect("parses").lines[0].text, "ab");
        let bare = text.trim_start_matches("<?xml version=\"1.0\"?>");
        assert_eq!(detect(bare), Format::Qrc);
    }

    #[test]
    fn the_offset_tag_moves_every_format() {
        for text in [
            "[offset:500]\n[00:01.00]<00:01.00>one<00:01.40>two<00:01.90>\n",
            "[offset:500]\n[1000,900]<0,400,0>one<400,500,0>two\n",
            "[offset:500]\n[1000,900]one(1000,400)two(1400,500)\n",
            "[offset:500]\n[4]one(1000,400)two(1400,500)\n",
        ] {
            let lyrics = parse(text).expect("parses");
            let line = &lyrics.lines[0];
            assert_eq!((line.start_ms, line.end_ms), (500, 1400), "{text}");
            let words: Vec<_> = line
                .syllables
                .iter()
                .map(|s| (s.start_ms, s.dur_ms))
                .collect();
            assert_eq!(words, [(500, 400), (900, 500)], "{text}");
            assert_eq!(lyrics.meta.offset_ms, 500);

            // A line pushed past the start of the track is cut there.
            let lyrics = parse(&text.replace("500]\n", "1200]\n")).expect("parses");
            let line = &lyrics.lines[0];
            assert_eq!((line.start_ms, line.end_ms), (0, 700), "{text}");
            assert_eq!(line.syllables[0].end_ms(), 200, "{text}");
            assert_eq!(line.syllables[1].start_ms, 200, "{text}");
        }

        let lines = "[type:LyricifyLines]\n[offset:500]\n[1000,1900]one two\n";
        let line = &parse(lines).expect("parses").lines[0];
        assert_eq!((line.start_ms, line.end_ms), (500, 1400));

        // The functions of the formats themselves do the same.
        let options = ParseOptions::default();
        for lyrics in [
            krc::parse_with("[offset:500]\n[1000,900]<0,900,0>one\n", options),
            qrc::parse_with("[offset:500]\n[1000,900]one(1000,900)\n", options),
            lyricify::parse_syllable_with("[offset:500]\n[4]one(1000,900)\n", options),
            lyricify::parse_lines_with(lines, options),
        ] {
            assert_eq!(lyrics.expect("parses").lines[0].start_ms, 500);
        }
    }

    #[test]
    fn a_manual_offset_works_for_every_format() {
        for text in [
            // It replaces the tag where there is one.
            "[offset:500]\n[00:01.00]one\n",
            "[offset:500]\n[1000,900]<0,400,0>one\n",
            "[offset:5000]\n[1000,900]one(1000,400)\n",
            "[4]one(1000,400)\n",
            "[type:LyricifyLines]\n[1000,1900]one\n",
            "[1000,900](1000,400,0)one\n",
            "<tt><body><div><p begin=\"1.0\" end=\"1.9\">one</p></div></body></tt>",
        ] {
            let lyrics = parse_with_offset(text, -200).expect("parses");
            assert_eq!(lyrics.lines[0].start_ms, 1200, "{text}");
            assert_eq!(lyrics.meta.offset_ms, -200, "{text}");
        }
    }

    #[test]
    fn absurd_times_never_overflow() {
        let (max, min) = (i64::MAX, i64::MIN);
        for text in [
            format!("[{max},{max}]<{max},1,0>x\n[0,900]<0,900,0>y\n"),
            format!("[{max},{max}]x({max},{max})\n[0,900]y(0,900)\n"),
            format!("[{max},{max}]({max},{max},0)x\n[0,900](0,900,0)y\n"),
            format!("[0,900](0,{max},0)x(0,900,0)y\n"),
            format!("[4]x({max},{max})y(0,900)\n"),
            format!("[type:LyricifyLines]\n[{max},{max}]x\n[0,900]y\n"),
            format!("[offset:{max}]\n[00:00.00]y\n"),
            format!("[offset:{min}]\n[00:00.00]y\n"),
            format!("[offset:{min}]\n[0,900]<0,900,0>y\n"),
            "<tt><p begin=\"-9e99\" end=\"9e99\">x</p><p begin=\"0\" end=\"0.9\">y</p></tt>"
                .to_string(),
        ] {
            let lyrics = parse(&text).expect("the sane line is read");
            for line in &lyrics.lines {
                let sane = 0..=DAY_MS;
                assert!(sane.contains(&line.start_ms), "{text}: {line:?}");
                assert!(sane.contains(&line.end_ms), "{text}: {line:?}");
            }
            for offset in [max, min] {
                let _ = parse_with_offset(&text, offset);
            }
        }
    }

    const DAY_MS: i64 = 24 * 60 * 60 * 1000;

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
    fn the_last_latin_line_of_several_is_the_romanisation() {
        let split = |lines: &[&str]| {
            let lines: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
            let (translation, romanization) = split_followers(&lines);
            (
                translation.unwrap_or_default(),
                romanization.unwrap_or_default(),
            )
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(split(&["Under the stars"]), pair("Under the stars", ""));
        assert_eq!(
            split(&["Bajo las estrellas", "hoshi no shita"]),
            pair("Bajo las estrellas", "hoshi no shita")
        );
        // Tone marks are Latin, a line without letters is nothing.
        assert_eq!(
            split(&["星夜里", "xīng yè lǐ", "♪"]),
            pair("星夜里 / ♪", "xīng yè lǐ")
        );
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
