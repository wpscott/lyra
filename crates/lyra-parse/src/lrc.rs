//! LRC and enhanced LRC parsing.
//!
//! Handles the dialects that actually show up in the wild: `mm:ss`, `mm:ss.xx`,
//! `mm:ss.xxx` and `mm:ss:xx` timestamps, several timestamps on one line (which
//! expand to one line each), the `[offset:]` tag, enhanced-LRC word timing with
//! `<mm:ss.xx>` markers, and unknown tags left untouched.
//!
//! The parser never panics on malformed input: every slice is taken at ASCII
//! boundaries and every numeric conversion is checked.

use lyra_model::{Line, Lyrics, Meta, Role, Syllable, SyncKind};

use crate::{ParseError, Result};

/// Assumed line duration when a line is the last one and no `[length:]` is given.
pub const DEFAULT_LINE_MS: i64 = 3_000;

struct Raw {
    start_ms: i64,
    text: String,
    words: Option<Vec<(i64, String)>>,
}

/// Parse an LRC document.
pub fn parse(text: &str, offset_override: Option<i64>) -> Result<Lyrics> {
    parse_with_options(text, offset_override, crate::ParseOptions::default())
}

/// Parse with explicit options.
pub fn parse_with_options(
    text: &str,
    offset_override: Option<i64>,
    options: crate::ParseOptions,
) -> Result<Lyrics> {
    let mut meta = Meta::default();
    let mut raw: Vec<Raw> = Vec::new();

    for (lineno, line) in text.lines().enumerate() {
        let line = if lineno == 0 {
            line.trim_start_matches('\u{feff}')
        } else {
            line
        };
        let mut rest = line.trim_end_matches('\r');
        let mut times: Vec<i64> = Vec::new();

        loop {
            let trimmed = rest.trim_start();
            if !trimmed.starts_with('[') {
                rest = trimmed;
                break;
            }
            let Some(close) = trimmed.find(']') else {
                rest = trimmed;
                break;
            };
            let inner = &trimmed[1..close];
            if let Some(ms) = parse_time_ms(inner) {
                times.push(ms);
            } else if let Some((key, value)) = inner.split_once(':') {
                apply_meta(&mut meta, key.trim(), value.trim());
            }
            rest = &trimmed[close + 1..];
        }

        let body = rest;
        if times.is_empty() {
            continue;
        }
        if body.is_empty() && !meta_is_interesting(&meta) {
            // A bare timestamp marks an instrumental gap; keep it as a blank line.
            for t in times {
                raw.push(Raw {
                    start_ms: t,
                    text: String::new(),
                    words: None,
                });
            }
            continue;
        }

        for t in times {
            let words = parse_word_tags(body, t);
            raw.push(Raw {
                start_ms: t,
                text: body.to_string(),
                words,
            });
        }
    }

    if raw.is_empty() {
        return Err(ParseError::new(0, "no timed lines found"));
    }

    raw.sort_by_key(|r| r.start_ms);

    // A bilingual file repeats the start time: the second line is the
    // translation and leaves the timeline so the first keeps its duration.
    let mut translations: Vec<Option<String>> = vec![None; raw.len()];
    if options.merge_translations {
        let mut merged: Vec<Raw> = Vec::with_capacity(raw.len());
        let mut merged_translations: Vec<Option<String>> = Vec::with_capacity(raw.len());
        for item in raw {
            let attach = match merged.last() {
                Some(last) => {
                    last.start_ms == item.start_ms
                        && item.words.is_none()
                        && !last.text.trim().is_empty()
                        && !item.text.trim().is_empty()
                        && merged_translations.last().map_or(false, |t| t.is_none())
                }
                None => false,
            };
            if attach {
                *merged_translations.last_mut().unwrap() = Some(item.text.trim().to_string());
            } else {
                merged.push(item);
                merged_translations.push(None);
            }
        }
        raw = merged;
        translations = merged_translations;
    }

    let offset = offset_override.unwrap_or(meta.offset_ms);
    let default_tail = meta.length_ms;

    let start_shift = -offset;
    let mut lyrics = Lyrics {
        meta: meta.clone(),
        lines: Vec::with_capacity(raw.len()),
        sync: SyncKind::Line,
    };

    for i in 0..raw.len() {
        // Timestamps are clamped at zero: a positive `[offset:]` can push early
        // lines before the start of the track, where they are unreachable anyway.
        let start = (raw[i].start_ms + start_shift).max(0);
        // The next line bounds this one, even when it shares the timestamp: two
        // lines at the same instant would otherwise overlap and the earlier one
        // would swallow the whole gap. A shared timestamp yields a zero-length
        // line, which `contains` never matches and `validate` accepts.
        let mut end = raw
            .get(i + 1)
            .map(|n| (n.start_ms + start_shift).max(0))
            .unwrap_or_else(|| {
                default_tail
                    .map(|len| (len + start_shift).max(start))
                    .unwrap_or(start + DEFAULT_LINE_MS)
            });
        if end < start {
            end = start;
        }

        let mut line = match &raw[i].words {
            Some(words) if !words.is_empty() => {
                let mut syllables = Vec::with_capacity(words.len());
                for (j, (t, txt)) in words.iter().enumerate() {
                    let syl_start = (t + start_shift).max(start);
                    let syl_end = words
                        .get(j + 1)
                        .map(|(nt, _)| (nt + start_shift).max(syl_start))
                        .unwrap_or(end)
                        .max(syl_start);
                    let dur = (syl_end - syl_start).max(1) as u32;
                    syllables.push(Syllable::new(txt.clone(), syl_start, dur));
                }
                let mut line = Line::from_syllables(syllables, Role::Lead);
                line.end_ms = end.max(line.end_ms);
                line
            }
            _ => Line::plain(raw[i].text.clone(), start, end),
        };

        line.translation = translations[i].clone();
        lyrics.lines.push(line);
    }

    let shift = |ms: i64| (ms + start_shift).max(0);
    lyrics.meta.offset_ms = offset;
    if let Some(len) = lyrics.meta.length_ms {
        lyrics.meta.length_ms = Some(shift(len));
    }

    lyrics.normalize();
    Ok(lyrics)
}

fn meta_is_interesting(meta: &Meta) -> bool {
    meta.title.is_some() || meta.artist.is_some() || meta.album.is_some()
}

fn apply_meta(meta: &mut Meta, key: &str, value: &str) {
    match key.to_ascii_lowercase().as_str() {
        "ti" => meta.title = Some(value.to_string()),
        "ar" => meta.artist = Some(value.to_string()),
        "al" => meta.album = Some(value.to_string()),
        "by" | "au" => meta.by = Some(value.to_string()),
        "offset" => {
            if let Ok(v) = value.trim().parse::<i64>() {
                meta.offset_ms = v;
            }
        }
        "length" => {
            if let Some(ms) = parse_time_ms(value) {
                meta.length_ms = Some(ms);
            }
        }
        _ => {}
    }
}

/// Parse `mm:ss`, `mm:ss.xx`, `mm:ss.xxx` or `mm:ss:xx` into milliseconds.
pub fn parse_time_ms(input: &str) -> Option<i64> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let mut parts = input.split(':');
    let minutes = parts.next()?;
    let seconds = parts.next()?;
    let fraction = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let minutes: i64 = parse_uint(minutes, 3)?;
    let (sec_str, frac_str) = match fraction {
        Some(f) => (seconds, Some(f)),
        None => match seconds.split_once('.') {
            Some((s, f)) => (s, Some(f)),
            None => (seconds, None),
        },
    };
    let seconds: i64 = parse_uint(sec_str, 2)?;
    if seconds >= 60 {
        return None;
    }
    let frac_ms = match frac_str {
        None => 0,
        Some(f) => {
            let f = f.trim();
            if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let digits = f.len().min(3);
            let value: i64 = f.get(..digits)?.parse().ok()?;
            match digits {
                1 => value * 100,
                2 => value * 10,
                _ => value,
            }
        }
    };
    Some(minutes * 60_000 + seconds * 1_000 + frac_ms)
}

fn parse_uint(s: &str, max_digits: usize) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() || s.len() > max_digits || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Split enhanced-LRC text into `(timestamp, text)` pairs.
///
/// Text before the first marker inherits `base_ms`, which is how players write a
/// short lead-in before the karaoke timing starts.
pub fn parse_word_tags(text: &str, base_ms: i64) -> Option<Vec<(i64, String)>> {
    if !text.contains('<') || !text.contains('>') {
        return None;
    }
    let mut out: Vec<(i64, String)> = Vec::new();
    let mut current = base_ms;
    let mut cursor = 0usize;
    let mut found = false;

    while let Some(open_rel) = text[cursor..].find('<') {
        let open = cursor + open_rel;
        let Some(close_rel) = text[open..].find('>') else {
            break;
        };
        let close = open + close_rel;
        let inner = &text[open + 1..close];
        match parse_time_ms(inner) {
            Some(t) => {
                let chunk = &text[cursor..open];
                if !chunk.is_empty() {
                    out.push((current, chunk.to_string()));
                }
                current = t;
                found = true;
                cursor = close + 1;
            }
            None => {
                // Not a timestamp, keep scanning past this bracket.
                cursor = open + 1;
            }
        }
    }

    if !found {
        return None;
    }
    let tail = &text[cursor..];
    if !tail.is_empty() {
        out.push((current, tail.to_string()));
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyra_model::SyncKind;

    #[test]
    fn parses_plain_lines() {
        let src = "[ti:Song]\n[ar:Artist]\n[00:01.00]first\n[00:03.50]second\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.meta.title.as_deref(), Some("Song"));
        assert_eq!(lyrics.meta.artist.as_deref(), Some("Artist"));
        assert_eq!(lyrics.len(), 2);
        assert_eq!(lyrics.lines[0].start_ms, 1000);
        assert_eq!(lyrics.lines[0].end_ms, 3500);
        assert_eq!(lyrics.lines[1].text, "second");
        assert_eq!(lyrics.sync, SyncKind::Line);
    }

    #[test]
    fn parses_three_fraction_digits() {
        assert_eq!(parse_time_ms("01:02.345"), Some(62_345));
        assert_eq!(parse_time_ms("01:02.34"), Some(62_340));
        assert_eq!(parse_time_ms("01:02.3"), Some(62_300));
        assert_eq!(parse_time_ms("01:02"), Some(62_000));
        assert_eq!(parse_time_ms("01:02:34"), Some(62_340));
    }

    #[test]
    fn rejects_nonsense_timestamps() {
        assert_eq!(parse_time_ms("ti:Song"), None);
        assert_eq!(parse_time_ms("99:99"), None);
        assert_eq!(parse_time_ms(""), None);
        assert_eq!(parse_time_ms("1:2:3:4"), None);
        assert_eq!(parse_time_ms("aa:bb"), None);
    }

    #[test]
    fn expands_multiple_timestamps() {
        let src = "[00:01.00][00:05.00]chorus\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.len(), 2);
        assert_eq!(lyrics.lines[0].start_ms, 1000);
        assert_eq!(lyrics.lines[1].start_ms, 5000);
    }

    #[test]
    fn applies_offset_tag() {
        let src = "[offset:+500]\n[00:01.00]a\n[00:02.00]b\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.meta.offset_ms, 500);
        assert_eq!(lyrics.lines[0].start_ms, 500);
        assert_eq!(lyrics.lines[1].start_ms, 1500);
    }

    #[test]
    fn offset_override_wins() {
        let src = "[offset:+500]\n[00:01.00]a\n";
        let lyrics = parse(src, Some(-200)).unwrap();
        assert_eq!(lyrics.lines[0].start_ms, 1200);
    }

    #[test]
    fn offset_never_goes_negative() {
        let src = "[00:00.20]a\n";
        let lyrics = parse(src, Some(1000)).unwrap();
        assert_eq!(lyrics.lines[0].start_ms, 0);
    }

    #[test]
    fn parses_enhanced_word_timing() {
        let src = "[00:10.00]<00:10.00>Hello <00:10.50>world\n[00:12.00]next\n";
        let lyrics = parse(src, None).unwrap();
        let line = &lyrics.lines[0];
        assert_eq!(line.syllables.len(), 2);
        assert_eq!(line.syllables[0].text, "Hello ");
        assert_eq!(line.syllables[0].start_ms, 10_000);
        assert_eq!(line.syllables[0].dur_ms, 500);
        assert_eq!(line.syllables[1].text, "world");
        assert_eq!(line.text, "Hello world");
        assert_eq!(lyrics.sync, SyncKind::Mixed);
    }

    #[test]
    fn enhanced_text_before_first_tag_uses_line_start() {
        let tags = parse_word_tags("<00:01.00>a<00:02.00>b", 0).unwrap();
        assert_eq!(tags, vec![(1000, "a".to_string()), (2000, "b".to_string())]);

        let tags = parse_word_tags("lead <00:05.00>in", 4000).unwrap();
        assert_eq!(tags[0], (4000, "lead ".to_string()));
        assert_eq!(tags[1], (5000, "in".to_string()));
    }

    #[test]
    fn angle_brackets_that_are_not_times_are_ignored() {
        assert_eq!(parse_word_tags("a < b > c", 0), None);
    }

    #[test]
    fn empty_document_is_an_error() {
        assert!(parse("", None).is_err());
        assert!(parse("[ti:only metadata]", None).is_err());
    }

    #[test]
    fn blank_timestamped_lines_are_kept() {
        let src = "[00:01.00]a\n[00:05.00]\n[00:09.00]b\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.len(), 3);
        assert_eq!(lyrics.lines[1].text, "");
        assert_eq!(lyrics.lines[1].start_ms, 5000);
        assert_eq!(lyrics.lines[1].end_ms, 9000);
    }

    #[test]
    fn last_line_uses_length_when_present() {
        let src = "[length:00:20]\n[00:10.00]a\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.lines[0].end_ms, 20_000);
    }

    #[test]
    fn last_line_gets_default_duration() {
        let src = "[00:10.00]a\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.lines[0].end_ms, 10_000 + DEFAULT_LINE_MS);
    }

    #[test]
    fn duplicate_timestamps_do_not_overlap() {
        let src = "[00:01.00]a\n[00:01.00]b\n[00:03.00]c\n";
        // Merging would turn the pair into a translation; this covers the case
        // where merging is off and both lines stay on the timeline.
        let options = crate::ParseOptions {
            merge_translations: false,
        };
        let lyrics = parse_with_options(src, None, options).unwrap();
        assert_eq!(lyrics.len(), 3);
        assert!(lyrics.validate().is_empty(), "{:?}", lyrics.validate());
        assert_eq!(lyrics.lines[2].start_ms, 3000);
    }
    #[test]
    fn parses_crlf_and_bom() {
        let src = "\u{feff}[00:01.00]a\r\n[00:02.00]b\r\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.len(), 2);
        assert_eq!(lyrics.lines[0].text, "a");
    }

    #[test]
    fn arbitrary_input_never_panics() {
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let alphabet: Vec<char> = "[]<>:,.-0123456789 \tabc\u{4e2d}\u{6587}\n"
            .chars()
            .collect();
        for _ in 0..2000 {
            let mut s = String::new();
            for _ in 0..48 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                s.push(alphabet[(state % alphabet.len() as u64) as usize]);
            }
            let _ = parse(&s, None);
            let _ = parse_word_tags(&s, 0);
        }
    }
}
