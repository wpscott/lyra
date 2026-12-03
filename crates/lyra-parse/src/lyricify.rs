//! Lyricify Syllable and Lyricify Lines parsing.
//!
//! Lyricify Syllable carries per-character timing and encodes voice information
//! in an undocumented integer prefix:
//!
//! ```text
//! [p]word (start,dur)word (start,dur)...
//! ```
//!
//! `p % 3` selects the duet alignment (`0` unspecified, `1` left, `2` right) and
//! `p >= 6` marks a background vocal line. The format also tolerates a
//! `[start,dur]` header in front of the syllables, produced when a QRC file was
//! converted without dropping the line timing; that header is used only when no
//! syllable parses.

use lyra_model::{Line, Lyrics, Meta, Role, Syllable, SyncKind};

use crate::{timing, ParseError, Result};

const DEFAULT_LINE_MS: i64 = 3_000;

/// One parsed line before it becomes a [`Line`].
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedLine {
    pub preset: Option<u32>,
    pub header: Option<(i64, i64)>,
    pub syllables: Vec<Syllable>,
    /// Text of a line that carries no timing, which is how a translation is
    /// written.
    pub text: String,
}

impl ParsedLine {
    fn is_empty(&self) -> bool {
        self.syllables.is_empty() && self.header.is_none()
    }
}

/// Map the syllable prefix to a voice.
pub fn role_from_preset(preset: u32) -> Role {
    if preset >= 6 {
        Role::Background
    } else {
        match preset % 3 {
            1 => Role::DuetLeft,
            2 => Role::DuetRight,
            _ => Role::Lead,
        }
    }
}

/// Parse a full Lyricify Syllable document.
pub fn parse_syllable(text: &str) -> Result<Lyrics> {
    parse_syllable_with(text, crate::ParseOptions::default())
}

/// Parse with explicit options.
pub fn parse_syllable_with(text: &str, options: crate::ParseOptions) -> Result<Lyrics> {
    read_syllable(text, options).map(|lyrics| crate::apply_offset(lyrics, None))
}

/// The document as it stands, with its `[offset:]` tag still to be applied.
pub(crate) fn read_syllable(text: &str, options: crate::ParseOptions) -> Result<Lyrics> {
    let mut parsed: Vec<ParsedLine> = Vec::new();
    let mut meta = Meta::default();

    for (i, line) in text.lines().enumerate() {
        let line = if i == 0 {
            line.trim_start_matches('\u{feff}')
        } else {
            line
        };
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if let Some(inner) = attr(line) {
            apply_meta(&mut meta, inner);
            continue;
        }
        parsed.push(parse_line(line));
    }

    if parsed.iter().all(ParsedLine::is_empty) {
        return Err(ParseError::new(0, "no syllable lines found"));
    }

    let mut lines: Vec<Line> = Vec::with_capacity(parsed.len());
    // Text-only lines belong to the timed line above them, which is how a
    // bilingual document is written in this format.
    let mut followers: Vec<Vec<String>> = Vec::with_capacity(parsed.len());
    for p in parsed {
        if p.is_empty() {
            if let Some(followers) = followers.last_mut() {
                followers.push(p.text);
            }
            continue;
        }
        let role = p.preset.map(role_from_preset).unwrap_or(Role::Lead);
        let line = if !p.syllables.is_empty() {
            Line::from_syllables(p.syllables, role)
        } else {
            let (start, dur) = p.header.unwrap_or((0, DEFAULT_LINE_MS));
            let end = start + dur.max(1);
            Line::plain(String::new(), start, end)
        };
        lines.push(line);
        followers.push(Vec::new());
    }
    if options.merge_translations {
        for (line, followers) in lines.iter_mut().zip(&followers) {
            if !line.text.trim().is_empty() {
                (line.translation, line.romanization) = crate::split_followers(followers);
            }
        }
    }
    lines.sort_by_key(|l| l.start_ms);
    for line in &mut lines {
        if line.end_ms <= line.start_ms {
            line.end_ms = line.start_ms + 1;
        }
    }

    let mut lyrics = Lyrics {
        meta,
        lines,
        sync: SyncKind::Syllable,
    };
    lyrics.normalize();
    if lyrics.lines.iter().all(|l| !l.is_syllable_synced()) {
        lyrics.sync = SyncKind::Line;
    }
    Ok(lyrics)
}

/// Parse a full Lyricify Lines document: `[start,end]text`.
pub fn parse_lines(text: &str) -> Result<Lyrics> {
    parse_lines_with(text, crate::ParseOptions::default())
}

/// Parse with explicit options.
pub fn parse_lines_with(text: &str, options: crate::ParseOptions) -> Result<Lyrics> {
    read_lines(text, options).map(|lyrics| crate::apply_offset(lyrics, None))
}

/// The document as it stands, with its `[offset:]` tag still to be applied.
pub(crate) fn read_lines(text: &str, options: crate::ParseOptions) -> Result<Lyrics> {
    let mut lines = Vec::new();
    let mut meta = Meta::default();

    for (i, raw) in text.lines().enumerate() {
        let raw = if i == 0 {
            raw.trim_start_matches('\u{feff}')
        } else {
            raw
        };
        let raw = raw.trim_end_matches('\r');
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(inner) = attr(trimmed) {
            apply_meta(&mut meta, inner);
            continue;
        }
        let Some(inner) = first_bracket(trimmed) else {
            continue;
        };
        let Some((start, end)) = parse_pair(inner) else {
            continue;
        };
        let body = &trimmed[inner.len() + 2..];
        let end = if end > start { end } else { start + 1 };
        lines.push(Line::plain(body.to_string(), start, end));
    }

    if lines.is_empty() {
        return Err(ParseError::new(0, "no [start,end] lines found"));
    }
    lines.sort_by_key(|l| l.start_ms);
    if options.merge_translations {
        lines = merge_translations(lines);
    }
    let mut lyrics = Lyrics {
        meta,
        lines,
        sync: SyncKind::Line,
    };
    lyrics.normalize();
    Ok(lyrics)
}

/// Attach the lines that repeat a start time to the first one there, and drop
/// them from the timeline.
fn merge_translations(lines: Vec<Line>) -> Vec<Line> {
    let mut merged: Vec<(Line, Vec<String>)> = Vec::with_capacity(lines.len());
    for line in lines {
        match merged.last_mut() {
            Some((first, followers))
                if first.start_ms == line.start_ms && !first.text.trim().is_empty() =>
            {
                followers.push(line.text);
            }
            _ => merged.push((line, Vec::new())),
        }
    }
    merged
        .into_iter()
        .map(|(mut line, followers)| {
            (line.translation, line.romanization) = crate::split_followers(&followers);
            line
        })
        .collect()
}

/// Parse a single Lyricify Syllable line.
pub fn parse_line(line: &str) -> ParsedLine {
    let mut rest = line;
    let mut preset = None;
    let mut header = None;

    if let Some(inner) = first_bracket(rest) {
        if let Some(p) = parse_preset(inner) {
            preset = Some(p);
            rest = &rest[inner.len() + 2..];
        } else if let Some((a, b)) = parse_pair(inner) {
            header = Some((a, b));
            rest = &rest[inner.len() + 2..];
        }
    }

    let syllables = parse_syllables(rest);
    let text = if syllables.is_empty() {
        rest.trim().to_string()
    } else {
        String::new()
    };
    ParsedLine {
        preset,
        header,
        syllables,
        text,
    }
}

/// Scan `text(start,dur)` groups out of a line body.
///
/// Text is everything between the previous group and the opening parenthesis, so
/// parentheses that are not timing pairs survive untouched.
pub fn parse_syllables(body: &str) -> Vec<Syllable> {
    timing::words_before(body, ('(', ')'), timing::parse_word_pair)
        .into_iter()
        .map(|((start, duration), text)| Syllable::new(text, start, duration))
        .collect()
}

fn attr(line: &str) -> Option<&str> {
    let inner = first_bracket(line)?;
    if inner.contains(':') {
        Some(inner)
    } else {
        None
    }
}

fn first_bracket(s: &str) -> Option<&str> {
    if !s.starts_with('[') {
        return None;
    }
    let close = s.find(']')?;
    Some(&s[1..close])
}

fn apply_meta(meta: &mut Meta, inner: &str) {
    let Some((key, value)) = inner.split_once(':') else {
        return;
    };
    match key.trim().to_ascii_lowercase().as_str() {
        "ti" => meta.title = Some(value.trim().to_string()),
        "ar" => meta.artist = Some(value.trim().to_string()),
        "al" => meta.album = Some(value.trim().to_string()),
        "by" | "au" => meta.by = Some(value.trim().to_string()),
        "offset" => meta.offset_ms = timing::parse_ms(value).unwrap_or(0),
        _ => {}
    }
}

fn parse_preset(inner: &str) -> Option<u32> {
    let s = inner.trim();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Parse `a,b` with both sides signed decimal integers.
pub fn parse_pair(inner: &str) -> Option<(i64, i64)> {
    timing::parse_pair(inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_syllables_with_spacing() {
        let line = parse_line("[4]Hate (14872,393)to (15265,190)give (15455,262)");
        assert_eq!(line.preset, Some(4));
        assert_eq!(line.syllables.len(), 3);
        assert_eq!(line.syllables[0].text, "Hate ");
        assert_eq!(line.syllables[0].start_ms, 14872);
        assert_eq!(line.syllables[2].text, "give ");
    }

    #[test]
    fn preset_controls_role() {
        assert_eq!(role_from_preset(4), Role::DuetLeft);
        assert_eq!(role_from_preset(5), Role::DuetRight);
        assert_eq!(role_from_preset(3), Role::Lead);
        assert_eq!(role_from_preset(6), Role::Background);
        assert_eq!(role_from_preset(8), Role::Background);
    }

    #[test]
    fn header_form_is_accepted() {
        let line = parse_line("[13181,5234]This (13181,474)town (13655,275)");
        assert_eq!(line.header, Some((13181, 5234)));
        assert_eq!(line.syllables.len(), 2);
    }

    #[test]
    fn header_only_line_becomes_plain_line() {
        let lyrics = parse_syllable("[1000,2000]instrumental\n").unwrap();
        assert_eq!(lyrics.len(), 1);
        assert_eq!(lyrics.lines[0].start_ms, 1000);
        assert_eq!(lyrics.lines[0].end_ms, 3000);
    }

    #[test]
    fn parentheses_in_text_survive() {
        let line = parse_line("a (b) c (10,20)tail");
        assert_eq!(line.syllables.len(), 1);
        assert_eq!(line.syllables[0].text, "a (b) c ");
        assert_eq!(line.syllables[0].start_ms, 10);
    }

    #[test]
    fn background_vocal_lines_are_marked() {
        let src = "[4]left (0,100)side\n[6]background (100,100)voice\n";
        let lyrics = parse_syllable(src).unwrap();
        assert_eq!(lyrics.lines[0].role, Role::DuetLeft);
        assert_eq!(lyrics.lines[1].role, Role::Background);
    }

    #[test]
    fn lines_format_parses_ranges() {
        let src = "[type:LyricifyLines]\n[5841,8298]Fever dream high\n[8298,11511]You know\n";
        let lyrics = parse_lines(src).unwrap();
        assert_eq!(lyrics.len(), 2);
        assert_eq!(lyrics.lines[0].start_ms, 5841);
        assert_eq!(lyrics.lines[0].end_ms, 8298);
        assert_eq!(lyrics.lines[1].text, "You know");
        assert_eq!(lyrics.sync, SyncKind::Line);
    }

    #[test]
    fn several_lines_at_once_stay_one_line() {
        let lines = "[type:LyricifyLines]\n\
                     [1000,4000]星の夜\n[1000,4000]星夜里\n[1000,4000]hoshi no yoru\n\
                     [5000,6000]next\n";
        let syllables = "[4]星(1000,400)の夜(1400,600)\n星夜里\nhoshi no yoru\n\
                         [4]next(5000,500)\n";
        for lyrics in [parse_lines(lines), parse_syllable(syllables)] {
            let lyrics = lyrics.unwrap();
            assert_eq!(lyrics.len(), 2);
            let line = &lyrics.lines[0];
            assert_eq!(line.text, "星の夜");
            assert_eq!(line.translation.as_deref(), Some("星夜里"));
            assert_eq!(line.romanization.as_deref(), Some("hoshi no yoru"));
        }
    }

    #[test]
    fn empty_input_is_an_error() {
        assert!(parse_syllable("").is_err());
        assert!(parse_lines("").is_err());
    }

    #[test]
    fn malformed_pairs_are_skipped() {
        assert_eq!(parse_pair("1,2"), Some((1, 2)));
        assert_eq!(parse_pair("1,"), None);
        assert_eq!(parse_pair("a,b"), None);
        assert_eq!(parse_pair("1"), None);
        assert!(parse_syllables("(1,2)(x,y)(3,4)").len() == 2);
    }

    #[test]
    fn arbitrary_input_never_panics() {
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let alphabet: Vec<char> = "[](),-.0123456789 \tabc\u{4e2d}\n".chars().collect();
        for _ in 0..2000 {
            let mut s = String::new();
            for _ in 0..40 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                s.push(alphabet[(state % alphabet.len() as u64) as usize]);
            }
            let _ = parse_syllable(&s);
            let _ = parse_lines(&s);
        }
    }
}
