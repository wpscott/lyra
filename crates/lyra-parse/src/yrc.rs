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

use crate::{Line, Lyrics, Meta, ParseError, ParseOptions, Result, Role, Syllable, SyncKind};

/// Whether `text` looks like a YRC document.
pub fn looks_like_yrc(text: &str) -> bool {
    text.lines()
        .find(|line| !line.trim().is_empty() && !line.trim().starts_with('{'))
        .map(|line| line.starts_with('[') && line.contains("]("))
        .unwrap_or(false)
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
    let rest = line.strip_prefix('[')?;
    let close = rest.find(']')?;
    let (start, duration) = parse_pair(&rest[..close])?;
    let body = &rest[close + 1..];

    let mut syllables = Vec::new();
    let mut cursor = 0usize;
    while let Some(open_rel) = body[cursor..].find('(') {
        let open = cursor + open_rel;
        let Some(close_rel) = body[open..].find(')') else {
            break;
        };
        let close = open + close_rel;
        let Some((word_start, word_duration)) = parse_three(&body[open + 1..close]) else {
            cursor = open + 1;
            continue;
        };
        let text_start = close + 1;
        let text_end = body[text_start..]
            .find('(')
            .map(|rel| text_start + rel)
            .unwrap_or(body.len());
        syllables.push(Syllable {
            start_ms: word_start,
            dur_ms: word_duration.min(u32::MAX as i64) as u32,
            text: body[text_start..text_end].to_string(),
        });
        cursor = text_end;
    }

    let text: String = syllables.iter().map(|s| s.text.as_str()).collect();
    let end_ms = if duration > 0 {
        start + duration
    } else {
        syllables
            .last()
            .map(|s| s.start_ms + s.dur_ms as i64)
            .unwrap_or(start)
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

fn parse_pair(input: &str) -> Option<(i64, i64)> {
    let (a, b) = input.split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// `start,duration,0` — the third field is always zero.
fn parse_three(input: &str) -> Option<(i64, i64)> {
    let mut parts = input.split(',');
    let start: i64 = parts.next()?.trim().parse().ok()?;
    let duration: i64 = parts.next()?.trim().parse().ok()?;
    if duration < 0 {
        return None;
    }
    Some((start, duration))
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
    fn documents_are_recognised_by_their_shape() {
        assert!(looks_like_yrc(SAMPLE));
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
