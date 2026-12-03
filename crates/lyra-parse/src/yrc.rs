//! NetEase's YRC: word-level timing with the same shape as KRC.
//!
//! ```text
//! [lineStart,lineDuration](wordStart,wordDuration,0)字(wordStart,wordDuration,0)字…
//! ```
//!
//! The times are absolute milliseconds, unlike KRC's line-relative offsets, and
//! the document usually opens with a run of `{"t":…}` credit lines that carry no
//! timing at all.
//!
//! Only some songs have a YRC track; the rest keep their line-synced LRC. A
//! parser failure is therefore never fatal to the caller — it means "this song
//! has no word-level data".

use crate::{timing, Line, Lyrics, Meta, ParseError, ParseOptions, Result, Role};
use crate::{Syllable, SyncKind};

/// Whether `text` looks like a YRC document.
pub fn looks_like_yrc(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('{'))
        .map(is_timed_line)
        .unwrap_or(false)
}

/// Whether a line opens the way only YRC does: `[start,duration](start,duration,0)`.
///
/// QRC has the same line header, and a word sung in brackets can follow it
/// directly, as in `[2000,1000](Ooh)(2000,1000)`. Only the three numbers tell
/// the two apart.
pub(crate) fn is_timed_line(line: &str) -> bool {
    timing::opens_with_a_timed_word(line, ('(', ')'))
}

/// Parse a YRC document.
pub fn parse_with(text: &str, _options: ParseOptions) -> Result<Lyrics> {
    let mut lyrics = Lyrics {
        meta: Meta::default(),
        lines: Vec::new(),
        sync: SyncKind::Syllable,
    };

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('{') {
            // Credit lines and blank lines carry no timing.
            continue;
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

/// `[start,duration](start,duration,0)text…`
fn parse_line(line: &str) -> Option<Line> {
    let (header, body) = line.strip_prefix('[')?.split_once(']')?;
    let (start, duration) = timing::parse_pair(header)?;
    let syllables: Vec<Syllable> = timing::words_after(body, ('(', ')'), timing::parse_word_triple)
        .into_iter()
        .map(|((start, duration), text)| Syllable::new(text, start, duration))
        .collect();

    let text: String = syllables.iter().map(|s| s.text.as_str()).collect();
    let end_ms = if duration > 0 {
        start + duration
    } else {
        syllables.last().map(|s| s.end_ms()).unwrap_or(start)
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = concat!(
        "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"唐恬\"}]}\n",
        "[1,4890](1,270,0)词(270,270,0)版(540,270,0)权\n",
        "[11140,3260](11140,270,0)录(11410,270,0)音\n"
    );

    #[test]
    fn reads_per_word_timing() {
        let lyrics = parse_with(SAMPLE, ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.lines.len(), 2, "the credit line is skipped");
        let first = &lyrics.lines[0];
        assert_eq!(first.start_ms, 1);
        assert_eq!(first.end_ms, 4891);
        assert_eq!(first.text, "词版权");
        assert_eq!(first.syllables.len(), 3);
        assert_eq!(first.syllables[0].start_ms, 1);
        assert_eq!(first.syllables[1].start_ms, 270);
        assert_eq!(first.syllables[1].dur_ms, 270);
        assert_eq!(lyrics.sync, SyncKind::Syllable);
    }

    #[test]
    fn words_carry_absolute_times() {
        let lyrics = parse_with(SAMPLE, ParseOptions::default()).expect("parses");
        let second = &lyrics.lines[1];
        assert_eq!(second.start_ms, 11140);
        assert_eq!(second.syllables[0].start_ms, 11140);
        assert_eq!(second.syllables[1].start_ms, 11410);
    }

    #[test]
    fn brackets_in_the_words_stay_in_the_line() {
        let words = |line: &str| -> Vec<String> {
            let lyrics = parse_with(line, ParseOptions::default()).expect("parses");
            let syllables = &lyrics.lines[0].syllables;
            syllables.iter().map(|s| s.text.clone()).collect()
        };
        assert_eq!(
            words("[0,1500](0,500,0)oh (500,500,0)(yeah) (1000,500,0)baby"),
            ["oh ", "(yeah) ", "baby"]
        );
        // Each bracket timed on its own.
        assert_eq!(
            words("[0,900](0,100,0)((100,700,0)Ooh(800,100,0))"),
            ["(", "Ooh", ")"]
        );
    }

    #[test]
    fn documents_are_recognised_by_their_shape() {
        assert!(looks_like_yrc(SAMPLE));
        assert!(!looks_like_yrc("[2000,1000](Ooh)(2000,1000)"), "QRC");
        assert!(!looks_like_yrc("[2000,1000](2000,400)(2400,600)"), "QRC");
        assert!(!looks_like_yrc("[00:01.00](1,2,3)"), "LRC");
        assert!(!looks_like_yrc("[00:01.00]plain lrc"));
        assert!(!looks_like_yrc("{\"t\":0}"));
        assert!(!looks_like_yrc(""));
    }

    #[test]
    fn a_document_without_timing_is_an_error() {
        assert!(parse_with("{\"t\":0,\"c\":[]}", ParseOptions::default()).is_err());
        assert!(parse_with("", ParseOptions::default()).is_err());
    }

    #[test]
    fn text_with_spaces_stays_with_its_word() {
        let line = "[100,900](100,200,0)Oh (300,200,0)no(500,400,0)!";
        let lyrics = parse_with(line, ParseOptions::default()).expect("parses");
        split_assert(&lyrics);
    }

    fn split_assert(lyrics: &Lyrics) {
        let words = &lyrics.lines[0].syllables;
        assert_eq!(words.len(), 3);
        assert_eq!(words[0].text, "Oh ");
        assert_eq!(words[1].text, "no");
        assert_eq!(words[2].text, "!");
    }
}
