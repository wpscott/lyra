//! Puts one service's translation under the lines of another.
//!
//! Only NetEase translates, and it rarely has the best timing. Its document says
//! which line each translation belongs to, so lines are paired by their words:
//! every service times a song in its own way.

use std::collections::{HashMap, HashSet};

use lyra_parse::{Format, Lyrics};

use crate::matcher;

/// How far apart two services put one line, when its words are not quite the same.
const NEAR_MS: i64 = 2_000;
/// How many lines around that time are compared letter by letter.
const NEIGHBOURS: usize = 8;

/// A translated line.
struct Donor {
    start_ms: i64,
    words: String,
    translation: String,
}

/// Put the translations in an LRC `document` under the lines they belong to.
///
/// Returns whether there were any. Lyrics that come with a translation keep it.
pub fn add(lyrics: &mut Lyrics, document: &str) -> bool {
    if lyrics.lines.iter().any(|line| line.translation.is_some()) {
        return false;
    }
    let Ok(translated) = lyra_parse::parse_with(document, Format::Lrc) else {
        return false;
    };
    let donors: Vec<Donor> = translated
        .lines
        .into_iter()
        .filter_map(|line| {
            Some(Donor {
                start_ms: line.start_ms,
                words: words(&line.text),
                translation: line.translation?,
            })
        })
        .collect();
    let mut same_words: HashMap<&str, Vec<&Donor>> = HashMap::new();
    for donor in &donors {
        same_words.entry(&donor.words).or_default().push(donor);
    }

    let sung: Vec<String> = lyrics.lines.iter().map(|line| words(&line.text)).collect();
    // A line that is sung somewhere is not another line's misheard version.
    let exact: HashSet<&str> = sung.iter().map(String::as_str).collect();

    let mut added = false;
    for (line, words) in lyrics.lines.iter_mut().zip(&sung) {
        if words.is_empty() || line.role.is_background() {
            continue;
        }
        let donor = match same_words.get(words.as_str()) {
            Some(same) => nearest(same, line.start_ms),
            None => around(&donors, line.start_ms)
                .filter(|donor| !exact.contains(donor.words.as_str()))
                .filter(|donor| matcher::nearly_equal(words, &donor.words, 3))
                .min_by_key(|donor| (donor.start_ms - line.start_ms).abs()),
        };
        if let Some(donor) = donor {
            line.translation = Some(donor.translation.clone());
            added = true;
        }
    }
    added
}

/// What has to be the same for two lines to be one: the letters and digits,
/// without asides in brackets unless there is nothing else.
fn words(text: &str) -> String {
    let words = matcher::normalize(text).replace(' ', "");
    if !words.is_empty() {
        return words;
    }
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The donor closest to a time, of a list in the order they are sung. A chorus can
/// be translated in more than one way.
fn nearest<'a>(donors: &[&'a Donor], start_ms: i64) -> Option<&'a Donor> {
    let after = donors.partition_point(|donor| donor.start_ms < start_ms);
    donors[after.saturating_sub(1)..]
        .iter()
        .take(2)
        .copied()
        .min_by_key(|donor| (donor.start_ms - start_ms).abs())
}

/// The donors sung at about a time.
fn around(donors: &[Donor], start_ms: i64) -> impl Iterator<Item = &Donor> {
    let first = donors.partition_point(|donor| donor.start_ms < start_ms - NEAR_MS);
    donors[first..]
        .iter()
        .take_while(move |donor| donor.start_ms <= start_ms + NEAR_MS)
        .take(NEIGHBOURS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The translation of each line of an LRC document, once those in `donors`
    /// have been added.
    fn translated(lines: &str, donors: &str) -> Vec<Option<String>> {
        let mut lyrics = lyra_parse::parse_with(lines, Format::Lrc).unwrap();
        add(&mut lyrics, donors);
        let lines = lyrics.lines.into_iter();
        lines.map(|line| line.translation).collect()
    }

    fn some(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    #[test]
    fn lines_are_paired_by_their_words() {
        // Another service times the song five seconds later, writes the words its
        // own way, and has a line that nobody translated.
        let lines = "[00:06.00]Hello, World!\n[00:08.00]Not translated\n[00:10.00]Second (yeah)\n[00:12.00]Day light\n";
        let donors = "[00:01.00]hello world\n[00:01.00]你好\n[00:05.00]Second\n[00:05.00]第二\n[00:07.00]daylight\n[00:07.00]日光\n";
        assert_eq!(
            translated(lines, donors),
            [some("你好"), None, some("第二"), some("日光")]
        );
    }

    #[test]
    fn a_line_heard_a_little_differently_is_found_by_its_time() {
        let donors = "[00:10.00]I'm gonna make it through\n[00:10.00]我会挺过去\n";
        let line = "I am going to make it through";
        for (time, expected) in [
            ("00:08.10", some("我会挺过去")),
            ("00:11.90", some("我会挺过去")),
            ("00:14.00", None),
        ] {
            assert_eq!(
                translated(&format!("[{time}]{line}\n"), donors),
                [expected],
                "{time}"
            );
        }
        for line in ["I'm gonna take you home", "Something else entirely"] {
            assert_eq!(
                translated(&format!("[00:10.00]{line}\n"), donors),
                [None],
                "{line}"
            );
        }

        // Of two that could be it, the one at that time.
        let donors = "[00:08.50]Gonna make it now\n[00:08.50]现在\n[00:10.20]Gonna make it then\n[00:10.20]那时\n";
        assert_eq!(
            translated("[00:10.00]Gonna make it when\n", donors),
            [some("那时")]
        );
    }

    #[test]
    fn a_background_line_has_no_translation_of_its_own() {
        let mut lyrics = lyra_parse::parse("[00:01.00]one\n[00:02.00]one\n").unwrap();
        lyrics.lines[1].role = lyra_parse::Role::Background;
        assert!(add(&mut lyrics, "[00:01.00]one\n[00:01.00]一\n"));
        assert_eq!(lyrics.lines[0].translation, some("一"));
        assert_eq!(lyrics.lines[1].translation, None);
    }

    #[test]
    fn a_line_that_is_sung_elsewhere_lends_its_translation_to_nobody() {
        // The service with the translation left out the second line.
        let lines = "[00:10.00]I want it all\n[00:11.50]I want it now\n";
        let donors = "[00:10.00]I want it all\n[00:10.00]全都要\n";
        assert_eq!(translated(lines, donors), [some("全都要"), None]);
    }

    #[test]
    fn a_repeated_line_takes_the_nearest_translation() {
        let lines = "[00:10.00]Again\n[01:00.00]Again\n[01:30.00]Again\n[02:00.00]Again\n";
        let donors = "[00:11.00]Again\n[00:11.00]再来\n[01:58.00]Again\n[01:58.00]又一次\n";
        assert_eq!(
            translated(lines, donors),
            [some("再来"), some("再来"), some("又一次"), some("又一次")]
        );
    }

    #[test]
    fn an_aside_on_its_own_is_a_line_too() {
        let donors = "[00:01.00](Ooh)\n[00:01.00](哦)\n";
        assert_eq!(translated("[00:01.00](Ooh)\n", donors), [some("(哦)")]);
        assert_eq!(
            translated("[00:01.00]♪\n", "[00:01.00]♪\n[00:01.00]x\n"),
            [None]
        );
    }

    #[test]
    fn a_translation_that_is_there_stays() {
        let own = "[00:01.00]one\n[00:01.00]eins\n[00:02.00]two\n";
        let donors = "[00:01.00]one\n[00:01.00]一\n[00:02.00]two\n[00:02.00]二\n";
        assert_eq!(translated(own, donors), [some("eins"), None]);
    }

    #[test]
    fn a_document_without_translations_adds_nothing() {
        let mut lyrics = lyra_parse::parse("[00:01.00]one\n").unwrap();
        for document in ["", "plain text", "[00:01.00]one\n", "[by:someone]\n"] {
            assert!(!add(&mut lyrics, document), "{document:?}");
        }
        // It is LRC whatever its credits look like.
        let document = "by a (1,2)\nand b (3,4)\n[00:01.00]one\n[00:01.00]一\n";
        assert!(add(&mut lyrics, document));
    }

    #[test]
    fn a_huge_document_does_not_take_long() {
        // Thousands of lines a millisecond apart, all alike or all different, and
        // one far longer than anybody sings.
        let document = |text: &dyn Fn(usize) -> String| -> String {
            let lines = (0..20_000).map(|ms| {
                let time = format!("[00:{:02}.{:03}]", ms / 1000, ms % 1000);
                format!("{time}{}\n{time}x\n", text(ms))
            });
            lines.collect()
        };
        let same = document(&|_| "aaaa".into());
        let different = document(&|ms| format!("b{ms}"));
        let long = format!("[00:30.00]{}\n[00:30.00]x\n", "ab".repeat(50_000));
        let half_same = document(&|ms| match ms % 2 {
            0 => "aaaa".into(),
            _ => format!("c{ms}"),
        });
        let lines = format!("{half_same}[00:30.00]{}\n", "ba".repeat(50_000));
        let mut lyrics = lyra_parse::parse_with(&lines, Format::Lrc).unwrap();
        assert_eq!(lyrics.lines.len(), 20_001);
        for line in &mut lyrics.lines {
            line.translation = None;
        }

        let begun = std::time::Instant::now();
        for donors in [&same, &different, &long] {
            add(&mut lyrics.clone(), donors);
        }
        assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
    }
}
