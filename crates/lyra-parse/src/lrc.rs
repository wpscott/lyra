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

use crate::{timing, ParseError, Result};

/// Assumed line duration when a line is the last one and no `[length:]` is given.
pub const DEFAULT_LINE_MS: i64 = 3_000;

struct Raw {
    start_ms: i64,
    text: String,
    words: Option<Vec<(i64, String)>>,
    /// The lines that repeat its start time.
    followers: Vec<String>,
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

        // A bare timestamp marks an instrumental gap; it stays as a blank line, and
        // so does a line of word tags without any words.
        for t in times {
            let words = parse_word_tags(rest, t);
            let text = match &words {
                Some(words) => words.iter().map(|(_, word)| word.as_str()).collect(),
                None => rest.to_string(),
            };
            raw.push(Raw {
                start_ms: t,
                text,
                words: words.filter(|words| !words.is_empty()),
                followers: Vec::new(),
            });
        }
    }

    if raw.is_empty() {
        return Err(ParseError::new(0, "no timed lines found"));
    }

    raw.sort_by_key(|r| r.start_ms);

    // A bilingual file repeats the start time: the second line is the
    // translation and leaves the timeline so the first keeps its duration.
    if options.merge_translations {
        let mut merged: Vec<Raw> = Vec::with_capacity(raw.len());
        for item in raw {
            match merged.last_mut() {
                Some(first)
                    if first.start_ms == item.start_ms
                        && item.words.is_none()
                        && !first.text.trim().is_empty() =>
                {
                    first.followers.push(item.text);
                }
                _ => merged.push(item),
            }
        }
        raw = merged;
    }

    let offset = offset_override
        .unwrap_or(meta.offset_ms)
        .clamp(-timing::MAX_MS, timing::MAX_MS);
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
            Some(words) => {
                let mut syllables = Vec::with_capacity(words.len());
                for (j, (t, txt)) in words.iter().enumerate() {
                    if txt.is_empty() {
                        // Only says when the word before it ends.
                        continue;
                    }
                    let syl_start = (t + start_shift).max(start);
                    // The last word runs to its closing tag. Without one, or with
                    // one that is not after the word, it runs to the next line.
                    let is_last = words[j + 1..].iter().all(|(_, txt)| txt.is_empty());
                    let syl_end = words
                        .get(j + 1)
                        .map(|(next, _)| next + start_shift)
                        .filter(|next| !is_last || *next > syl_start)
                        .unwrap_or(end)
                        .max(syl_start);
                    let dur = (syl_end - syl_start).max(1) as u32;
                    syllables.push(Syllable::new(txt.clone(), syl_start, dur));
                }
                Line::from_syllables(syllables, Role::Lead)
            }
            None => Line::plain(raw[i].text.clone(), start, end),
        };

        (line.translation, line.romanization) = crate::split_followers(&raw[i].followers);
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

fn apply_meta(meta: &mut Meta, key: &str, value: &str) {
    match key.to_ascii_lowercase().as_str() {
        "ti" => meta.title = Some(value.to_string()),
        "ar" => meta.artist = Some(value.to_string()),
        "al" => meta.album = Some(value.to_string()),
        "by" | "au" => meta.by = Some(value.to_string()),
        "offset" => meta.offset_ms = timing::parse_ms(value).unwrap_or(0),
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
/// short lead-in before the karaoke timing starts. A marker without text after it
/// gives an empty text, which says when the word before it ends.
///
/// `None` means there are no markers, an empty list that there is nothing else.
pub fn parse_word_tags(text: &str, base_ms: i64) -> Option<Vec<(i64, String)>> {
    let text = text.trim_end();
    let tags = timing::groups(text, ('<', '>'), parse_time_ms);
    if tags.is_empty() {
        return None;
    }

    let mut words: Vec<(i64, String)> = Vec::with_capacity(tags.len() + 1);
    let mut after_space = true;
    let mut add = |start_ms: i64, chunk: &str| {
        // `<00:01.00> one <00:01.50> two` has a space on both sides of a marker.
        let chunk = if after_space {
            chunk.trim_start()
        } else {
            chunk
        };
        if !chunk.is_empty() {
            after_space = chunk.ends_with(char::is_whitespace);
        } else if words.last().map_or(true, |(_, word)| word.is_empty()) {
            return;
        }
        words.push((start_ms, chunk.to_string()));
    };
    let mut start_ms = base_ms;
    let mut from = 0;
    for tag in tags {
        add(start_ms, &text[from..tag.start]);
        start_ms = tag.timing;
        from = tag.end;
    }
    add(start_ms, &text[from..]);
    Some(words)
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
    fn a_closing_tag_ends_the_last_word() {
        let src = "[00:01.00]<00:01.00>one <00:01.50>two<00:02.00>\n[00:10.00]next\n";
        let lyrics = parse(src, None).unwrap();
        let line = &lyrics.lines[0];
        assert_eq!(line.text, "one two");
        assert_eq!(line.syllables.len(), 2);
        assert_eq!(line.syllables[1].end_ms(), 2000);
        assert_eq!(
            line.end_ms, 2000,
            "the line is over, not stretched to the next"
        );

        // Without a closing tag the last word runs to the next line.
        let src = "[00:01.00]<00:01.00>one <00:01.50>two\n[00:10.00]next\n";
        assert_eq!(parse(src, None).unwrap().lines[0].end_ms, 10_000);
    }

    #[test]
    fn a_tag_without_text_is_a_pause() {
        let src = "[00:01.00]<00:01.00>one<00:01.50><00:02.00>two<00:02.50>\n";
        let lyrics = parse(src, None).unwrap();
        let words = &lyrics.lines[0].syllables;
        assert_eq!(words.len(), 2);
        assert_eq!((words[0].start_ms, words[0].end_ms()), (1000, 1500));
        assert_eq!((words[1].start_ms, words[1].end_ms()), (2000, 2500));
    }

    #[test]
    fn a_closing_tag_before_its_word_says_nothing() {
        // The second line repeats the word times of the first one.
        let src = "[00:01.00][00:05.00]<00:01.00>one<00:02.00>\n[00:09.00]next\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(
            (lyrics.lines[0].end_ms, lyrics.lines[1].end_ms),
            (2000, 9000)
        );
    }

    #[test]
    fn spaces_around_the_tags_are_one_space() {
        let src = "[00:01.00] <00:01.00> one <00:01.50> two <00:02.00> \n[00:09.00]next\n";
        let lyrics = parse(src, None).unwrap();
        let line = &lyrics.lines[0];
        assert_eq!(line.text, "one two ");
        assert_eq!(line.syllables.len(), 2);
        assert_eq!(line.end_ms, 2000);

        // A space at the end of the line is no word that lasts to the next one.
        let src = "[00:01.00]<00:01.00>one<00:02.00> \n[00:09.00]next\n";
        assert_eq!(parse(src, None).unwrap().lines[0].end_ms, 2000);
    }

    #[test]
    fn a_line_of_tags_alone_is_blank() {
        let src = "[00:01.00]<00:01.00>one<00:02.00>\n[00:05.00]<00:05.00>\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.lines[1].text, "");
        assert!(lyrics.lines[1].syllables.is_empty());
    }

    #[test]
    fn an_angle_bracket_in_the_words_stays_in_the_line() {
        let tags = parse_word_tags("<00:01.00>I <3 you<00:02.00>!", 0).unwrap();
        assert_eq!(
            tags,
            vec![(1000, "I <3 you".to_string()), (2000, "!".to_string())]
        );
    }

    #[test]
    fn several_lines_at_once_stay_one_line() {
        // Either order: only the romanisation is in Latin letters.
        for followers in [["星夜里", "hoshi no yoru"], ["hoshi no yoru", "星夜里"]] {
            let src = format!(
                "[00:01.00]星の夜\n[00:01.00]{}\n[00:01.00]{}\n[00:05.00]next\n",
                followers[0], followers[1]
            );
            let lyrics = parse(&src, None).unwrap();
            assert_eq!(lyrics.len(), 2, "{followers:?}");
            let line = &lyrics.lines[0];
            assert_eq!((line.start_ms, line.end_ms), (1000, 5000));
            assert_eq!(line.text, "星の夜");
            assert_eq!(line.translation.as_deref(), Some("星夜里"));
            assert_eq!(line.romanization.as_deref(), Some("hoshi no yoru"));
        }

        // Credits are written that way too, and none of them may be lost.
        let src = "[00:00.00]作词：甲\n[00:00.00]作曲：乙\n[00:00.00]编曲：丙\n[00:12.00]first\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.len(), 2);
        assert_eq!(lyrics.lines[0].text, "作词：甲");
        assert_eq!(
            lyrics.lines[0].translation.as_deref(),
            Some("作曲：乙 / 编曲：丙")
        );
        assert!(lyrics.lines[0].romanization.is_none());
    }

    #[test]
    fn a_blank_translation_does_not_hide_its_line() {
        // NetEase's translation track has a bare timestamp for such a line.
        let src = "[00:01.00]la la la\n[00:05.00]next\n[00:01.00]\n[00:05.00]下一句\n";
        let lyrics = parse(src, None).unwrap();
        assert_eq!(lyrics.len(), 2);
        assert_eq!(lyrics.lines[0].text, "la la la");
        assert_eq!(lyrics.lines[0].end_ms, 5000);
        assert!(lyrics.lines[0].translation.is_none());
        assert_eq!(lyrics.lines[1].translation.as_deref(), Some("下一句"));

        // The other way round, the words are the line.
        let src = "[00:01.00]\n[00:01.00]words\n[00:05.00]next\n";
        let words = &parse(src, None).unwrap().lines[1];
        assert_eq!((words.text.as_str(), words.end_ms), ("words", 5000));
    }

    #[test]
    fn a_file_without_real_times_does_not_become_one_endless_row() {
        let first_of = |name: &str| {
            let src: Vec<String> = (0..50).map(|n| format!("[00:00.00]{name}{n}")).collect();
            parse(&src.join("\n"), None).unwrap().lines.swap_remove(0)
        };
        let line = first_of("第");
        assert_eq!(line.translation.as_deref(), Some("第1 / 第2 / 第3"));
        let line = first_of("no. ");
        assert_eq!(line.translation.as_deref(), Some("no. 1 / no. 2 / no. 3"));
        assert_eq!(line.romanization.as_deref(), Some("no. 4"));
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
