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
//! One `<p>` is a line and each `<span>` inside it is a syllable, which is the
//! same split the karaoke wipe already draws. Two roles are worth keeping:
//! `ttm:role="x-translation"` is the translated line, and `x-bg` marks a
//! background vocal.
//!
//! This is a reader, not a validator: unknown elements are skipped, and a
//! document with no timed `<p>` is an error rather than an empty lyric.

use crate::{Line, Lyrics, Meta, ParseError, ParseOptions, Result, Role, Syllable, SyncKind};

/// Parse a TTML document.
pub fn parse_with(text: &str, options: ParseOptions) -> Result<Lyrics> {
    let mut lyrics = Lyrics {
        meta: Meta::default(),
        lines: Vec::new(),
        sync: SyncKind::Syllable,
    };

    for block in elements(text, "p") {
        let Some(line) = parse_paragraph(&block) else {
            continue;
        };
        if line.text.trim().is_empty() && line.syllables.is_empty() {
            continue;
        }
        if line.translation.is_some() && options.merge_translations {
            // A translation paragraph carries no timing of its own.
            if let Some(previous) = lyrics.lines.last_mut() {
                previous.translation = line.translation;
                continue;
            }
        }
        if line.romanization.is_some() {
            // Same for the romanisation: it describes the line above, and a line
            // of its own would be drawn as lyrics in a language nobody asked for.
            if let Some(previous) = lyrics.lines.last_mut() {
                previous.romanization = line.romanization;
                continue;
            }
        }
        lyrics.lines.push(line);
    }

    if lyrics.lines.is_empty() {
        return Err(ParseError::new(0, "no timed paragraphs"));
    }
    lyrics.lines.sort_by_key(|line| line.start_ms);
    Ok(lyrics)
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

fn parse_paragraph(block: &Block) -> Option<Line> {
    let translation_role = role_of(&block.attrs).as_deref() == Some("x-translation");
    let background_role = role_of(&block.attrs).as_deref() == Some("x-bg");
    let roman_role = matches!(
        role_of(&block.attrs).as_deref(),
        Some("x-roman") | Some("x-romanization")
    );

    let mut syllables = Vec::new();
    for span in elements(&block.inner, "span") {
        let Some(text) = text_of(&span.inner) else {
            continue;
        };
        let text = decode_entities(&text);
        let start = attribute_ms(&span.attrs, "begin");
        let end = attribute_ms(&span.attrs, "end");
        match (start, end) {
            (Some(start), Some(end)) if end >= start => syllables.push(Syllable {
                start_ms: start,
                dur_ms: (end - start).min(u32::MAX as i64) as u32,
                text,
            }),
            _ => {
                // An untimed span belongs to the syllable before it.
                if let Some(last) = syllables.last_mut() {
                    last.text.push_str(&text);
                } else if !text.is_empty() {
                    syllables.push(Syllable {
                        start_ms: 0,
                        dur_ms: 0,
                        text,
                    });
                }
            }
        }
    }

    let begin = attribute_ms(&block.attrs, "begin");
    let end = attribute_ms(&block.attrs, "end");

    let text = if syllables.is_empty() {
        decode_entities(&text_of(&block.inner).unwrap_or_default())
    } else {
        syllables.iter().map(|s| s.text.as_str()).collect()
    };

    let start_ms = begin
        .or_else(|| syllables.first().map(|s| s.start_ms))
        .unwrap_or(0);
    let end_ms = end
        .or_else(|| syllables.last().map(|s| s.start_ms + s.dur_ms as i64))
        .unwrap_or(start_ms);

    let role = if background_role {
        Role::Background
    } else {
        Role::Lead
    };
    let translation = if translation_role {
        Some(text.clone())
    } else {
        None
    };
    let romanization = if roman_role { Some(text.clone()) } else { None };
    Some(Line {
        start_ms,
        end_ms,
        text,
        translation,
        romanization,
        syllables,
        role,
        ruby: Vec::new(),
    })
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
        .map(|text| decode_entities(&text))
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
    Some(decode_entities(&rest[..end]))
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
    match parts.next() {
        None => Some((first * 1000.0).round() as i64),
        Some(second) => {
            let second: f64 = second.parse().ok()?;
            match parts.next() {
                // mm:ss(.mmm)
                None => Some((first * 60_000.0 + second * 1000.0).round() as i64),
                // hh:mm:ss(.mmm)
                Some(third) => {
                    let third: f64 = third.parse().ok()?;
                    Some((first * 3_600_000.0 + second * 60_000.0 + third * 1000.0).round() as i64)
                }
            }
        }
    }
}

fn decode_entities(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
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
    }

    #[test]
    fn a_document_without_timing_is_an_error() {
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
