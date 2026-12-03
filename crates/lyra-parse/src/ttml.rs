//! TTML, the timed-text format Apple Music and others publish.
//!
//! The shape that matters here:
//!
//! ```xml
//! <p begin="00:00:12.000" end="00:00:15.500">
//!   <span begin="00:00:12.000" end="00:00:12.400">暖</span>
//!   <span begin="00:00:12.400" end="00:00:12.900">暖</span>
//! </p>
//! ```
//!
//! One `<p>` is a line and each timed `<span>` inside it is a syllable, which is
//! the same split the karaoke wipe already draws. White space between the spans
//! separates the words. Three roles are worth keeping, on a paragraph that
//! follows the line or on a span inside it: `ttm:role="x-translation"` is the
//! translation, `x-roman` the romanisation, and `x-bg` marks a background vocal.
//!
//! This is a reader, not a validator: unknown elements are skipped, and a
//! document with no timed `<p>` is an error rather than an empty lyric.

use crate::xml::{self, Token};
use crate::{timing, Line, Lyrics, Meta, ParseError, ParseOptions, Result, Role};
use crate::{Syllable, SyncKind};

/// Parse a TTML document.
pub fn parse_with(text: &str, options: ParseOptions) -> Result<Lyrics> {
    let mut lines: Vec<Line> = Vec::new();
    // The line of the last sung paragraph. Those that translate or romanise it
    // come after it.
    let mut sung: Option<usize> = None;

    for block in elements(text, "p") {
        let (time, voices) = parse_paragraph(&block);
        let mut sung_here = None;
        // The line that each voice became, if it became one.
        let mut placed: Vec<Option<usize>> = Vec::with_capacity(voices.len());
        for voice in voices {
            let part = voice.part;
            let above = voice.within.map_or(sung, |around| placed[around]);
            let line = voice.into_line(time.unwrap_or_default());
            let mut place = None;
            match (part, above) {
                _ if line.text.trim().is_empty() => {}
                (Part::Translation, Some(above)) if options.merge_translations => {
                    lines[above].translation = Some(line.text);
                }
                // A line of its own would be drawn as lyrics in a language nobody
                // asked for.
                (Part::Romanization, Some(above)) => {
                    lines[above].romanization = Some(line.text);
                }
                // Nothing says when it is sung.
                _ if time.is_none() => {}
                _ => {
                    place = Some(lines.len());
                    lines.push(line);
                }
            }
            placed.push(place);
            if matches!(part, Part::Lead | Part::Background) {
                sung_here = sung_here.or(place);
            }
        }
        sung = sung_here.or(sung);
    }

    if lines.is_empty() {
        return Err(ParseError::new(0, "no timed paragraphs"));
    }
    // The sort keeps a backing vocal behind its line, which starts with it.
    lines.sort_by_key(|line| line.start_ms);
    Ok(Lyrics {
        meta: Meta::default(),
        lines,
        sync: SyncKind::Syllable,
    })
}

/// Read the title and artist out of the document's metadata, when present.
pub fn parse_meta(text: &str) -> Meta {
    let mut meta = Meta::default();
    for tag in ["ttm:title", "title"] {
        if let Some(value) = first_element_text(text, tag) {
            meta.title = Some(value);
            break;
        }
    }
    if let Some(value) =
        first_element_text(text, "ttm:agent").or_else(|| attribute_of(text, "ttm:agent", "xml:id"))
    {
        meta.artist = Some(value);
    }
    meta
}

/// One `<p>` block, as attributes plus inner markup.
struct Block {
    attrs: String,
    inner: String,
}

/// What the words of a paragraph or span are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Lead,
    Background,
    Translation,
    Romanization,
}

impl Part {
    fn of(attrs: &str) -> Part {
        match role_of(attrs).as_deref() {
            Some("x-bg") => Part::Background,
            Some("x-translation") => Part::Translation,
            Some("x-roman" | "x-romanization") => Part::Romanization,
            _ => Part::Lead,
        }
    }

    /// Whether a span of this kind is apart from the words around it.
    fn stands_out_of(self, around: Part) -> bool {
        match self {
            Part::Lead => false,
            Part::Background => around == Part::Lead,
            Part::Translation | Part::Romanization => {
                matches!(around, Part::Lead | Part::Background)
            }
        }
    }
}

/// What stands between two words. Of several, the one further down counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    Space,
    /// White space with a line break in it.
    Indentation,
    /// `<br/>`
    Break,
}

/// The words of one part of a paragraph, as they are read.
struct Voice {
    part: Part,
    /// The voice it was found in, unless it is the paragraph's own.
    within: Option<usize>,
    syllables: Vec<Syllable>,
    /// The words ahead of the first syllable, which is all of them in a paragraph
    /// that is only timed as a whole.
    untimed: String,
    /// When the next word is sung: a span says so before its text comes.
    next: Option<(i64, u32)>,
    /// What came since the last word.
    gap: Option<Gap>,
}

impl Voice {
    fn new(part: Part, within: Option<usize>) -> Self {
        Self {
            part,
            within,
            syllables: Vec::new(),
            untimed: String::new(),
            next: None,
            gap: None,
        }
    }

    fn push(&mut self, text: &str) {
        for ch in text.chars() {
            // What XML calls white space. A no-break space is a character.
            let gap = match ch {
                ' ' | '\t' => Some(Gap::Space),
                '\r' | '\n' => Some(Gap::Indentation),
                _ => None,
            };
            if gap.is_some() {
                self.gap = self.gap.max(gap);
                continue;
            }
            if let (Some(gap), Some(before)) = (self.gap.take(), self.last_char()) {
                match gap {
                    Gap::Break => self.words().push('\n'),
                    // A document that is indented for reading has white space
                    // between all its spans, also where the script has none.
                    Gap::Indentation if is_unspaced(before) || is_unspaced(ch) => {}
                    Gap::Indentation | Gap::Space => self.words().push(' '),
                }
            }
            if let Some((start_ms, dur_ms)) = self.next.take() {
                self.syllables.push(Syllable::new("", start_ms, dur_ms));
            }
            self.words().push(ch);
        }
    }

    /// Text without a time of its own belongs to the syllable before it.
    fn words(&mut self) -> &mut String {
        match self.syllables.last_mut() {
            Some(last) => &mut last.text,
            None => &mut self.untimed,
        }
    }

    fn last_char(&self) -> Option<char> {
        let words = self.syllables.last().map_or(&self.untimed, |s| &s.text);
        words.chars().last()
    }

    fn into_line(mut self, (start_ms, end_ms): (i64, i64)) -> Line {
        let mut text = self.untimed;
        if let Some(first) = self.syllables.first_mut() {
            first.text.insert_str(0, &text);
            text = self.syllables.iter().map(|s| s.text.as_str()).collect();
        }
        Line {
            start_ms,
            end_ms,
            text,
            syllables: self.syllables,
            role: match self.part {
                Part::Background => Role::Background,
                _ => Role::Lead,
            },
            ..Line::default()
        }
    }
}

/// Han, kana and full-width signs. Korean does put spaces between its words.
fn is_unspaced(ch: char) -> bool {
    matches!(ch,
        '\u{3000}'..='\u{30FF}'
        | '\u{31F0}'..='\u{31FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FF00}'..='\u{FFEF}'
        | '\u{20000}'..='\u{3FFFF}'
    )
}

/// An element of a paragraph that is still open.
struct Open<'a> {
    name: &'a str,
    /// Where its words go. Text in anything but a span is not part of the lyric.
    voice: Option<usize>,
    /// Whether it says when its words are sung.
    timed: bool,
}

/// How far back the start of a closed element is looked for, which keeps a
/// document full of unclosed ones cheap.
const MAX_DEPTH: usize = 64;

/// When a paragraph is sung, if anything in it says so, and its voices: first the
/// paragraph's own, then one for each span that stands out of it.
fn parse_paragraph(block: &Block) -> (Option<(i64, i64)>, Vec<Voice>) {
    let mut voices = vec![Voice::new(Part::of(&block.attrs), None)];
    let mut open: Vec<Open> = Vec::new();
    for token in xml::tokens(&block.inner) {
        let current = open.last().map_or(Some(0), |element| element.voice);
        match token {
            Token::Text(text) => {
                if let Some(voice) = current {
                    voices[voice].push(&xml::decode_entities(text));
                }
            }
            Token::Open { name, .. } if name.eq_ignore_ascii_case("br") => {
                if let Some(voice) = current {
                    voices[voice].gap = Some(Gap::Break);
                }
            }
            Token::Open { empty: true, .. } => {}
            Token::Open { name, attrs, .. } => {
                let voice = current.filter(|_| name == "span").map(|around| {
                    let part = Part::of(attrs);
                    if !part.stands_out_of(voices[around].part) {
                        return around;
                    }
                    voices.push(Voice::new(part, Some(around)));
                    voices.len() - 1
                });
                let time = span_time(attrs);
                if let (Some(voice), Some(time)) = (voice, time) {
                    voices[voice].next = Some(time);
                }
                open.push(Open {
                    name,
                    voice,
                    timed: time.is_some(),
                });
            }
            Token::Close(name) => {
                // What was never closed ends with the element around it.
                let inside = open
                    .iter()
                    .rev()
                    .take(MAX_DEPTH)
                    .position(|element| element.name == name);
                let keep = inside.map_or(open.len(), |inside| open.len() - inside - 1);
                for element in open.drain(keep..) {
                    if let (Some(voice), true) = (element.voice, element.timed) {
                        voices[voice].next = None;
                    }
                }
            }
        }
    }

    let words = || voices.iter().flat_map(|voice| &voice.syllables);
    let begin = attribute_ms(&block.attrs, "begin");
    let end = attribute_ms(&block.attrs, "end");
    let time = begin
        .or_else(|| words().map(|word| word.start_ms).min())
        .map(|start| {
            let end = end.or_else(|| words().map(|word| word.end_ms()).max());
            (start, end.unwrap_or(start).max(start))
        });
    (time, voices)
}

/// The start and length of a span that has both its times.
fn span_time(attrs: &str) -> Option<(i64, u32)> {
    let start = attribute_ms(attrs, "begin")?;
    let end = attribute_ms(attrs, "end")?;
    Some((start, u32::try_from(end - start).ok()?))
}

/// Every `<tag ...>` … `</tag>` or `<tag ... />` in `source`.
fn elements(source: &str, tag: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let open_tag = format!("<{tag}");
    let close_tag = format!("</{tag}>");
    let mut from = 0;
    while let Some(rel) = source[from..].find(&open_tag) {
        let start = from + rel;
        // `<p` must not be `<pt` or `<publisher`.
        let after = start + open_tag.len();
        match source[after..].chars().next() {
            Some(c) if c.is_ascii_alphanumeric() || c == ':' || c == '-' || c == '_' => {
                from = after;
                continue;
            }
            _ => {}
        }
        let Some(gt_rel) = source[after..].find('>') else {
            break;
        };
        let gt = after + gt_rel;
        let attrs = source[after..gt].to_string();
        if attrs.ends_with('/') {
            out.push(Block {
                attrs,
                inner: String::new(),
            });
            from = gt + 1;
            continue;
        }
        let Some(close_rel) = source[gt..].find(&close_tag) else {
            break;
        };
        let close = gt + close_rel;
        out.push(Block {
            attrs,
            inner: source[gt + 1..close].to_string(),
        });
        from = close + close_tag.len();
    }
    out
}

/// The text of an element with its tags removed.
fn text_of(markup: &str) -> Option<String> {
    let mut out = String::with_capacity(markup.len());
    let mut depth = 0usize;
    let mut rest = markup;
    loop {
        let Some(lt) = rest.find('<') else {
            if depth == 0 {
                out.push_str(rest);
            }
            break;
        };
        if depth == 0 {
            out.push_str(&rest[..lt]);
        }
        let Some(gt_rel) = rest[lt..].find('>') else {
            break;
        };
        let tag = &rest[lt..lt + gt_rel + 1];
        if tag.starts_with("</") {
            depth = depth.saturating_sub(1);
        } else if !tag.ends_with("/>") {
            depth += 1;
        } else if tag.eq_ignore_ascii_case("<br/>") || tag.eq_ignore_ascii_case("<br />") {
            out.push('\n');
        }
        rest = &rest[lt + gt_rel + 1..];
    }
    Some(out)
}

fn first_element_text(source: &str, tag: &str) -> Option<String> {
    elements(source, tag)
        .first()
        .and_then(|block| text_of(&block.inner))
        .map(|text| xml::decode_entities(&text))
        .filter(|text| !text.trim().is_empty())
}

fn attribute_of(source: &str, tag: &str, name: &str) -> Option<String> {
    elements(source, tag)
        .first()
        .and_then(|block| attribute(&block.attrs, name))
}

fn role_of(attrs: &str) -> Option<String> {
    attribute(attrs, "ttm:role").or_else(|| attribute(attrs, "role"))
}

fn attribute(attrs: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = attrs.find(&needle)? + needle.len();
    let rest = &attrs[start..];
    let end = rest.find('"')?;
    Some(xml::decode_entities(&rest[..end]))
}

fn attribute_ms(attrs: &str, name: &str) -> Option<i64> {
    attribute(attrs, name).and_then(|value| parse_time_ms(&value))
}

/// `hh:mm:ss.mmm`, `mm:ss.mmm` or plain seconds.
pub fn parse_time_ms(value: &str) -> Option<i64> {
    let value = value.trim().trim_end_matches('s');
    if value.is_empty() {
        return None;
    }
    let mut parts = value.split(':');
    let first: f64 = parts.next()?.parse().ok()?;
    let ms = match parts.next() {
        None => first * 1000.0,
        Some(second) => {
            let second: f64 = second.parse().ok()?;
            match parts.next() {
                // mm:ss(.mmm)
                None => first * 60_000.0 + second * 1000.0,
                // hh:mm:ss(.mmm)
                Some(third) => {
                    let third: f64 = third.parse().ok()?;
                    first * 3_600_000.0 + second * 60_000.0 + third * 1000.0
                }
            }
        }
    };
    // Written so that "nan" is refused as well.
    (ms.abs() <= timing::MAX_MS as f64).then_some(ms.round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <head><metadata>
    <ttm:title>Test Song</ttm:title>
    <ttm:agent type="person" xml:id="v1"/>
  </metadata></head>
  <body><div>
    <p begin="00:00:12.000" end="00:00:15.500">
      <span begin="00:00:12.000" end="00:00:12.400">暖</span><span begin="00:00:12.400" end="00:00:12.900">暖</span><span begin="00:00:12.900" end="00:00:13.400">的</span>
    </p>
    <p begin="00:00:15.500" end="00:00:18.000" ttm:role="x-translation">Warm and warm</p>
    <p begin="00:00:18.000" end="00:00:20.000">line two</p>
  </div></body>
</tt>"#;

    #[test]
    fn a_romanisation_paragraph_attaches_to_the_line_above() {
        let document = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body><div>
    <p begin="00:00:01.000" end="00:00:04.000">星降る夜に</p>
    <p begin="00:00:01.000" end="00:00:04.000" ttm:role="x-translation">Under the falling stars</p>
    <p begin="00:00:01.000" end="00:00:04.000" ttm:role="x-roman">hoshi furu yoru ni</p>
    <p begin="00:00:05.000" end="00:00:08.000">second</p>
  </div></body>
</tt>"#;
        let lyrics = parse_with(document, ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.lines.len(), 2, "two sung lines, not four paragraphs");
        assert_eq!(lyrics.lines[0].text, "星降る夜に");
        assert_eq!(
            lyrics.lines[0].translation.as_deref(),
            Some("Under the falling stars")
        );
        assert_eq!(
            lyrics.lines[0].romanization.as_deref(),
            Some("hoshi furu yoru ni")
        );
    }
    #[test]
    fn reads_paragraphs_and_syllables() {
        let lyrics = parse_with(SAMPLE, ParseOptions::default()).expect("parses");
        assert_eq!(
            lyrics.lines.len(),
            2,
            "the translation is folded into the line above"
        );
        let first = &lyrics.lines[0];
        assert_eq!(first.start_ms, 12_000);
        assert_eq!(first.end_ms, 15_500);
        assert_eq!(first.text, "暖暖的");
        assert_eq!(first.syllables.len(), 3);
        assert_eq!(first.syllables[0].start_ms, 12_000);
        assert_eq!(first.syllables[0].dur_ms, 400);
        assert_eq!(first.syllables[2].start_ms, 12_900);
        assert_eq!(first.translation.as_deref(), Some("Warm and warm"));
    }

    #[test]
    fn a_line_without_spans_still_has_timing() {
        let lyrics = parse_with(SAMPLE, ParseOptions::default()).expect("parses");
        let second = &lyrics.lines[1];
        assert_eq!(second.text, "line two");
        assert_eq!(second.start_ms, 18_000);
        assert_eq!(second.end_ms, 20_000);
        assert!(second.syllables.is_empty());
    }

    #[test]
    fn translations_can_stay_on_the_timeline() {
        let options = ParseOptions {
            merge_translations: false,
        };
        let lyrics = parse_with(SAMPLE, options).expect("parses");
        assert_eq!(lyrics.lines.len(), 3);
        assert!(lyrics.lines[0].translation.is_none());
    }

    #[test]
    fn times_parse_in_every_shape() {
        assert_eq!(parse_time_ms("00:00:12.400"), Some(12_400));
        assert_eq!(parse_time_ms("01:02.500"), Some(62_500));
        assert_eq!(parse_time_ms("01:02:03.000"), Some(3_723_000));
        assert_eq!(parse_time_ms("12.5"), Some(12_500));
        assert_eq!(parse_time_ms("12.5s"), Some(12_500));
        assert_eq!(parse_time_ms(""), None);
        assert_eq!(parse_time_ms("junk"), None);
        for absurd in ["nan", "inf", "-9e99", "9999999999:00:00"] {
            assert_eq!(parse_time_ms(absurd), None, "{absurd}");
        }
    }

    #[test]
    fn metadata_is_read_where_present() {
        let meta = parse_meta(SAMPLE);
        assert_eq!(meta.title.as_deref(), Some("Test Song"));
    }

    #[test]
    fn entities_and_line_breaks_survive() {
        let doc =
            r#"<tt><body><div><p begin="1.000" end="2.000">a &amp; b<br/>c</p></div></body></tt>"#;
        let lyrics = parse_with(doc, ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.lines[0].text, "a & b\nc");

        // Between two words only, and instead of the white space around it.
        let lines = lines_of(r#"<p begin="1" end="2"><br/>a <br /> b<br/></p>"#);
        assert_eq!(lines[0].text, "a\nb");
    }

    /// The lines of a document whose `<div>` holds `paragraphs`.
    fn lines_of(paragraphs: &str) -> Vec<Line> {
        let doc = format!("<tt><body><div>{paragraphs}</div></body></tt>");
        parse_with(&doc, ParseOptions::default())
            .expect("parses")
            .lines
    }

    #[test]
    fn numeric_entities_are_decoded() {
        let lines = lines_of(
            r#"<p begin="1" end="2">don&#8217;t &#x27;stop&#x27; &amp;lt; &bogus; &#xD800; &</p>"#,
        );
        assert_eq!(lines[0].text, "don’t 'stop' &lt; &bogus; &#xD800; &");
    }

    #[test]
    fn spaces_between_words_survive() {
        let text = |inner: &str| {
            let lines = lines_of(&format!(r#"<p begin="1" end="3">{inner}</p>"#));
            let words = &lines[0].syllables;
            assert_eq!(words.len(), 2, "{inner}");
            assert_eq!((words[0].start_ms, words[1].start_ms), (1000, 2000));
            lines[0].text.clone()
        };
        let hello = r#"<span begin="1" end="2">Hello</span>"#;
        let world = r#"<span begin="2" end="3">world</span>"#;
        assert_eq!(text(&format!("{hello} {world}")), "Hello world");
        assert_eq!(text(&format!("{hello}, {world}")), "Hello, world");
        assert_eq!(text(&format!("{hello}{world}")), "Helloworld", "one word");

        // Indentation separates words, but not characters that need no space.
        assert_eq!(text(&format!("\n  {hello}\n  {world}\n")), "Hello world");
        let warm = r#"<span begin="1" end="2">暖</span>"#;
        let of = r#"<span begin="2" end="3">的</span>"#;
        assert_eq!(text(&format!("\n  {warm}\n  {of}\n")), "暖的");
        assert_eq!(text(&format!("{warm} {of}")), "暖 的");
        assert_eq!(text(&format!("{warm}\n  {world}")), "暖world");
        assert_eq!(text(&format!("{hello}\n  {of}")), "Hello的");
    }

    #[test]
    fn what_is_not_a_timed_span_has_its_place() {
        // Words without a time go with the syllable before them, the first ones
        // with the one after them.
        let lines = lines_of(
            r#"<p begin="1" end="9">Oh <span begin="2" end="3">hey</span><span begin="3" end="4"> </span>you</p>"#,
        );
        let words = &lines[0].syllables;
        assert_eq!(words.len(), 1);
        assert_eq!(
            (words[0].start_ms, words[0].text.as_str()),
            (2000, "Oh hey you")
        );

        // Anything that is not a span holds no lyrics.
        let lines = lines_of(r#"<p begin="5" end="2">Hello <x>a<span>b</span></x> you</p>"#);
        assert_eq!(lines[0].text, "Hello you");
        assert_eq!((lines[0].start_ms, lines[0].end_ms), (5000, 5000));
    }

    #[test]
    fn an_inline_translation_is_not_sung() {
        let notes = r#"<span ttm:role="x-translation" xml:lang="zh-CN">你好</span><span ttm:role="x-roman">ni hao</span>"#;
        let words = r#"<span begin="1" end="2">Hello</span> <span begin="2" end="3">you</span>"#;
        // Timed by word and timed by line.
        for (sung, count) in [(words, 2), ("Hello you", 0)] {
            let lines = lines_of(&format!(r#"<p begin="1" end="3">{sung}{notes}</p>"#));
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].text, "Hello you");
            assert_eq!(lines[0].syllables.len(), count);
            assert_eq!(lines[0].translation.as_deref(), Some("你好"));
            assert_eq!(lines[0].romanization.as_deref(), Some("ni hao"));
        }

        // With merging off it stays on the timeline, as a paragraph does.
        let doc = format!(r#"<tt><p begin="1" end="3">{words}{notes}</p></tt>"#);
        let options = ParseOptions {
            merge_translations: false,
        };
        let lines = parse_with(&doc, options).expect("parses").lines;
        assert_eq!(lines.len(), 2);
        assert_eq!(
            (lines[0].text.as_str(), &lines[0].translation),
            ("Hello you", &None)
        );
        assert_eq!(
            (lines[1].text.as_str(), &lines[1].translation),
            ("你好", &None)
        );
        assert_eq!(lines[1].start_ms, 1000);
    }

    #[test]
    fn inline_backing_vocals_are_a_line_of_their_own() {
        let backing = r#"<span ttm:role="x-bg"><span begin="2" end="2.5">(ooh</span> <span begin="2.5" end="3">aah)</span><span ttm:role="x-translation">（哦）</span></span>"#;
        let lines = lines_of(&format!(
            r#"<p begin="1" end="4"><span begin="1" end="2">Hello</span> {backing}</p><p begin="1" end="4" ttm:role="x-translation">你好</p><p begin="5" end="6">next</p>"#
        ));
        assert_eq!(lines.len(), 3);
        assert_eq!(
            (lines[0].text.as_str(), lines[0].role),
            ("Hello", Role::Lead)
        );
        assert_eq!(lines[0].translation.as_deref(), Some("你好"));
        assert_eq!(
            (lines[1].text.as_str(), lines[1].role),
            ("(ooh aah)", Role::Background)
        );
        assert_eq!(lines[1].syllables[1].start_ms, 2500);
        assert_eq!(lines[1].translation.as_deref(), Some("（哦）"));

        // It lasts as long as the line it backs, which stays the current one.
        assert_eq!((lines[1].start_ms, lines[1].end_ms), (1000, 4000));
        let mut cursor = crate::Cursor::new();
        assert_eq!(cursor.active(&lines, 2_600), Some(0));
        assert_eq!(cursor.active(&lines, 4_500), Some(0));

        // Timed by line: the words around the backing vocal are the lyric.
        let lines =
            lines_of(r#"<p begin="1" end="4">Hello <span ttm:role="x-bg">(ooh)</span> there</p>"#);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["Hello there", "(ooh)"]);
    }

    #[test]
    fn unclosed_elements_do_not_lose_the_words() {
        let deep = "<span>".repeat(100_000);
        let lines = lines_of(&format!(r#"<p begin="1" end="2">{deep}word</p>"#));
        assert_eq!(lines[0].text, "word");

        // One inside a closed element ends with it.
        let lines = lines_of(
            r#"<p begin="1" end="4">Hello <span ttm:role="x-bg">(ooh)<x></span> there</p>"#,
        );
        assert_eq!(lines[0].text, "Hello there");
    }

    #[test]
    fn a_document_without_timing_is_an_error() {
        let untimed = "<tt><body><div><p>words</p></div></body></tt>";
        assert!(parse_with(untimed, ParseOptions::default()).is_err());
        assert!(parse_with("<tt><body></body></tt>", ParseOptions::default()).is_err());
        assert!(parse_with("", ParseOptions::default()).is_err());
    }

    #[test]
    fn background_lines_are_marked() {
        let doc = r#"<tt><body><div><p begin="1.000" end="2.000" ttm:role="x-bg">(ooh)</p></div></body></tt>"#;
        let lyrics = parse_with(doc, ParseOptions::default()).expect("parses");
        assert_eq!(lyrics.lines[0].role, Role::Background);
    }
}
