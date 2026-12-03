//! Japanese furigana: pull readings out of a lyric line.
//!
//! Three spellings cover what Japanese lyric files actually use:
//!
//! ```text
//! 東京《とうきょう》      the bracket form from printed Japanese
//! 東京(とうきょう)        the form most lyric sites use
//! {東京|とうきょう}       an explicit base and reading
//! ```
//!
//! The first two are only taken as a reading when the contents are all kana and
//! the characters before them are kanji. `(yeah)` and `(Uh)` survive untouched,
//! and so does a Chinese title such as 电影《不能说的秘密》.

use lyra_model::Ruby;

/// Split a line into its visible text and the readings that belong above it.
pub fn extract(text: &str) -> (String, Vec<Ruby>) {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut ruby: Vec<Ruby> = Vec::new();
    let mut index = 0;

    while index < chars.len() {
        let ch = chars[index];

        if ch == '{' {
            if let Some(close) = find_close(&chars, index, '}') {
                let inner: String = chars[index + 1..close].iter().collect();
                if let Some((base, reading)) = inner.split_once('|') {
                    let base = base.trim();
                    let reading = reading.trim();
                    if !base.is_empty() && !reading.is_empty() {
                        let start = out.len();
                        out.extend(base.chars());
                        ruby.push(Ruby {
                            start,
                            len: base.chars().count(),
                            reading: reading.to_string(),
                        });
                        index = close + 1;
                        continue;
                    }
                }
            }
        }

        if ch == '《' {
            if let Some(close) = find_close(&chars, index, '》') {
                let reading: String = chars[index + 1..close].iter().collect();
                let reading = reading.trim();
                if !reading.is_empty() && reading.chars().all(is_kana) {
                    if let Some((start, len)) = kanji_run(&out) {
                        ruby.push(Ruby {
                            start,
                            len,
                            reading: reading.to_string(),
                        });
                        index = close + 1;
                        continue;
                    }
                }
            }
        }

        if ch == '(' {
            if let Some(close) = find_close(&chars, index, ')') {
                let reading: String = chars[index + 1..close].iter().collect();
                let reading = reading.trim();
                if !reading.is_empty() && reading.chars().all(is_kana) {
                    if let Some((start, len)) = kanji_run(&out) {
                        ruby.push(Ruby {
                            start,
                            len,
                            reading: reading.to_string(),
                        });
                        index = close + 1;
                        continue;
                    }
                }
            }
        }

        out.push(ch);
        index += 1;
    }

    (out.into_iter().collect(), ruby)
}

/// How far a bracket reaches. Readings are short, and looking to the end of the
/// line for each bracket makes a line full of them take seconds.
const MAX_READING: usize = 64;

fn find_close(chars: &[char], from: usize, close: char) -> Option<usize> {
    chars
        .iter()
        .enumerate()
        .skip(from + 1)
        .take(MAX_READING)
        .find(|(_, c)| **c == close)
        .map(|(index, _)| index)
}

/// Start and length of the kanji run that ends the output so far.
fn kanji_run(out: &[char]) -> Option<(usize, usize)> {
    let mut start = out.len();
    while start > 0 && is_kanji(out[start - 1]) {
        start -= 1;
    }
    if start == out.len() {
        None
    } else {
        Some((start, out.len() - start))
    }
}

fn is_kanji(ch: char) -> bool {
    matches!(ch,
        '\u{4E00}'..='\u{9FFF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{3005}'   // 々
        | '\u{3006}'   // 〆
    )
}

fn is_kana(ch: char) -> bool {
    matches!(ch,
        '\u{3041}'..='\u{309F}'  // hiragana
        | '\u{30A0}'..='\u{30FF}' // katakana which includes the long vowel mark
        | '\u{3005}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading_of(text: &str) -> (String, String) {
        let (stripped, ruby) = extract(text);
        assert_eq!(ruby.len(), 1, "{text:?} got {ruby:?}");
        (stripped, ruby[0].reading.clone())
    }

    #[test]
    fn bracket_form_annotates_the_kanji_run() {
        let (stripped, reading) = reading_of("東京《とうきょう》の夜");
        assert_eq!(stripped, "東京の夜");
        assert_eq!(reading, "とうきょう");
    }

    #[test]
    fn paren_form_needs_kana_and_a_kanji_in_front() {
        let (stripped, reading) = reading_of("東京(とうきょう)の夜");
        assert_eq!(stripped, "東京の夜");
        assert_eq!(reading, "とうきょう");

        // Latin in parentheses is lyric text, not a reading.
        let (text, ruby) = extract("Yeah (yeah)");
        assert!(ruby.is_empty());
        assert_eq!(text, "Yeah (yeah)");

        // Kana with nothing to annotate stays put.
        let (text, ruby) = extract("(ららら)");
        assert!(ruby.is_empty());
        assert_eq!(text, "(ららら)");
    }

    #[test]
    fn bracket_form_needs_kana_too() {
        for text in [
            "电影《不能说的秘密》主题曲",
            "我爱《红楼梦》",
            "映画《Your Name》",
        ] {
            let (stripped, ruby) = extract(text);
            assert_eq!(stripped, text);
            assert!(ruby.is_empty(), "{text:?} produced {ruby:?}");
        }
        let (_, reading) = reading_of("珈琲《コーヒー》");
        assert_eq!(reading, "コーヒー");
    }

    #[test]
    fn explicit_brace_form_names_its_own_base() {
        let (stripped, reading) = reading_of("ここに{東京|とうきょう}がある");
        assert_eq!(stripped, "ここに東京がある");
        assert_eq!(reading, "とうきょう");
    }

    #[test]
    fn indices_count_characters_of_the_stripped_text() {
        let (stripped, ruby) = extract("夜の東京《とうきょう》");
        assert_eq!(stripped, "夜の東京");
        assert_eq!(ruby[0].start, 2);
        assert_eq!(ruby[0].len, 2);
    }

    #[test]
    fn several_readings_can_share_a_line() {
        let (stripped, ruby) = extract("東京《とうきょう》と大阪《おおさか》");
        assert_eq!(stripped, "東京と大阪");
        assert_eq!(ruby.len(), 2);
        assert_eq!(ruby[1].start, 3);
    }

    #[test]
    fn a_line_full_of_brackets_is_cheap() {
        // Following each one to the end of the line would take minutes.
        let line = "(".repeat(400_000);
        assert_eq!(extract(&line), (line, Vec::new()));
    }

    #[test]
    fn unmatched_markers_are_kept() {
        for text in [
            "東京《とうきょう",
            "{東京|とうきょう",
            "東京(",
            "plain text",
        ] {
            let (stripped, ruby) = extract(text);
            assert_eq!(stripped, text);
            assert!(ruby.is_empty(), "{text:?} produced {ruby:?}");
        }
    }

    #[test]
    fn katakana_and_ascii_arcs_do_not_break_the_line() {
        let (stripped, ruby) = extract("サマータイム (Summer Time)");
        assert!(ruby.is_empty());
        assert_eq!(stripped, "サマータイム (Summer Time)");
    }
}
