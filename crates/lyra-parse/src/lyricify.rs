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

use crate::{ParseError, Result};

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
    // A text-only line is a translation of the timed line above it, which is
    // how a bilingual document is written in this format.
    let mut last_timed: Option<usize> = None;
    for p in parsed.iter() {
        if p.syllables.is_empty() && p.header.is_none() {
            let text = p.text.trim();
            if options.merge_translations && !text.is_empty() {
                if let Some(index) = last_timed {
                    if lines[index].translation.is_none() && !lines[index].text.trim().is_empty() {
                        lines[index].translation = Some(text.to_string());
                        continue;
                    }
                }
            }
            continue;
        }
        let role = p.preset.map(role_from_preset).unwrap_or(Role::Lead);
        let line = if !p.syllables.is_empty() {
            Line::from_syllables(p.syllables.clone(), role)
        } else {
            let (start, dur) = p.header.unwrap_or((0, DEFAULT_LINE_MS));
            let end = start + dur.max(1);
            Line::plain(String::new(), start, end)
        };
        last_timed = Some(lines.len());
        lines.push(line);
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
        merge_translations(&mut lines);
    }
    let mut lyrics = Lyrics {
        meta,
        lines,
        sync: SyncKind::Line,
    };
    lyrics.normalize();
    Ok(lyrics)
}

/// Attach a line that repeats the start time as the translation of the one
/// before it, and drop it from the timeline.
fn merge_translations(lines: &mut Vec<Line>) {
    let mut merged: Vec<Line> = Vec::with_capacity(lines.len());
    for line in lines.drain(..) {
        let attach = match merged.last() {
            Some(last) => {
                last.start_ms == line.start_ms
                    && line.syllables.is_empty()
                    && !last.text.trim().is_empty()
                    && !line.text.trim().is_empty()
                    && last.translation.is_none()
            }
            None => false,
        };
        if attach {
            merged.last_mut().unwrap().translation = Some(line.text.trim().to_string());
        } else {
            merged.push(line);
        }
    }
    *lines = merged;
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
/// Scan `(start,dur)text` groups out of a line body.
///
/// Text is everything between the previous group and the opening parenthesis, so
/// parentheses that are not timing pairs survive untouched.
pub fn parse_syllables(body: &str) -> Vec<Syllable> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    let mut text_start = 0usize;

    while cursor < body.len() {
        let Some(open_rel) = body[cursor..].find('(') else {
            break;
        };
        let open = cursor + open_rel;
        let Some(close_rel) = body[open..].find(')') else {
            break;
        };
        let close = open + close_rel;
        let inner = &body[open + 1..close];
        match parse_pair(inner) {
            Some((start, dur)) if dur >= 0 => {
                let text = &body[text_start..open];
                out.push(Syllable::new(text, start, dur as u32));
                text_start = close + 1;
                cursor = close + 1;
            }
            _ => {
                cursor = open + 1;
            }
        }
    }

    out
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
        "offset" => {
            if let Ok(v) = value.trim().parse::<i64>() {
                meta.offset_ms = v;
            }
        }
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
    let (a, b) = inner.split_once(',')?;
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return None;
    }
    if !is_int(a) || !is_int(b) {
        return None;
    }
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn is_int(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit())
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
