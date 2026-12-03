//! What the bracketed formats share: how they write times, and how to tell a
//! timing group such as `(12000,300)` from a bracket in the lyric.

/// Times beyond this, about eleven days, are noise. Refusing them where they are
/// read keeps every later sum far from overflowing.
pub(crate) const MAX_MS: i64 = 1_000_000_000;

/// A whole number of milliseconds.
pub(crate) fn parse_ms(field: &str) -> Option<i64> {
    let ms = field.trim().parse().ok()?;
    (-MAX_MS..=MAX_MS).contains(&ms).then_some(ms)
}

/// `start,duration`, as KRC, QRC and YRC write in front of a line.
pub(crate) fn parse_pair(input: &str) -> Option<(i64, i64)> {
    let (start, duration) = input.split_once(',')?;
    Some((parse_ms(start)?, parse_ms(duration)?))
}

/// `start,duration`, as QRC and Lyricify Syllable write after a word.
pub(crate) fn parse_word_pair(input: &str) -> Option<(i64, u32)> {
    let (start, duration) = parse_pair(input)?;
    Some((start, u32::try_from(duration).ok()?))
}

/// `start,duration,0`, as KRC and YRC write before a word.
pub(crate) fn parse_word_triple(input: &str) -> Option<(i64, u32)> {
    let (pair, flag) = input.rsplit_once(',')?;
    parse_ms(flag)?;
    parse_word_pair(pair)
}

/// A timing group and where it stands in the line.
pub(crate) struct Group<T> {
    /// The opening bracket.
    pub start: usize,
    /// Just past the closing bracket.
    pub end: usize,
    pub timing: T,
}

/// Every group in `body` that `read` understands.
///
/// Lyrics have brackets of their own, as in `(Ooh)` or `<3`. A group holds none,
/// so only the opening bracket nearest to a closing one can start it, and
/// whatever `read` turns down is text.
pub(crate) fn groups<T>(
    body: &str,
    (open, close): (char, char),
    read: impl Fn(&str) -> Option<T>,
) -> Vec<Group<T>> {
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(length) = body[cursor..].find(close) {
        let closing = cursor + length;
        if let Some(offset) = body[cursor..closing].rfind(open) {
            let start = cursor + offset;
            let end = closing + close.len_utf8();
            let inner = &body[start + open.len_utf8()..closing];
            if let Some(timing) = read(inner) {
                out.push(Group { start, end, timing });
            }
        }
        cursor = closing + close.len_utf8();
    }
    out
}

/// Words whose timing comes first, as in `<0,500,0>Hel<500,500,0>lo`.
pub(crate) fn words_after<T>(
    body: &str,
    brackets: (char, char),
    read: impl Fn(&str) -> Option<T>,
) -> Vec<(T, &str)> {
    let groups = groups(body, brackets, read);
    let mut ends: Vec<usize> = groups.iter().skip(1).map(|group| group.start).collect();
    ends.push(body.len());
    groups
        .into_iter()
        .zip(ends)
        .map(|(group, end)| (group.timing, &body[group.end..end]))
        .collect()
}

/// Words whose timing comes last, as in `Hel(0,500)lo(500,500)`.
pub(crate) fn words_before<T>(
    body: &str,
    brackets: (char, char),
    read: impl Fn(&str) -> Option<T>,
) -> Vec<(T, &str)> {
    let mut from = 0;
    groups(body, brackets, read)
        .into_iter()
        .map(|group| {
            let text = &body[from..group.start];
            from = group.end;
            (group.timing, text)
        })
        .collect()
}

/// Whether a line opens with `[start,duration]` and then, right away, a
/// `start,duration,0` group in these brackets. Only KRC and YRC lines do.
pub(crate) fn opens_with_a_timed_word(line: &str, (open, close): (char, char)) -> bool {
    let Some((header, body)) = line.strip_prefix('[').and_then(|rest| rest.split_once(']')) else {
        return false;
    };
    let word = body
        .trim_start()
        .strip_prefix(open)
        .and_then(|rest| rest.split_once(close));
    parse_pair(header).is_some() && word.and_then(|(word, _)| parse_word_triple(word)).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_numbers_within_reason() {
        assert_eq!(parse_ms(" 1500 "), Some(1500));
        assert_eq!(parse_ms("+500"), Some(500));
        assert_eq!(parse_ms("-500"), Some(-500));
        for absurd in ["", "1.5", "x", "1000000001", "-9223372036854775808", "1e3"] {
            assert_eq!(parse_ms(absurd), None, "{absurd:?}");
        }
    }

    #[test]
    fn groups_have_a_fixed_number_of_fields() {
        assert_eq!(parse_word_pair("12000, 300"), Some((12_000, 300)));
        assert_eq!(parse_word_pair("12000,-300"), None);
        assert_eq!(parse_word_pair("1,2,3"), None);
        assert_eq!(parse_word_triple("12000,300,0"), Some((12_000, 300)));
        assert_eq!(parse_word_triple("1,2"), None);
        assert_eq!(parse_word_triple("1,2,3,4"), None);
        assert_eq!(parse_word_triple("1,2,x"), None);
    }

    #[test]
    fn a_timed_word_has_to_follow_the_header() {
        let is_krc = |line| opens_with_a_timed_word(line, ('<', '>'));
        assert!(is_krc("[0,900]<0,400,0>a"));
        assert!(is_krc("[0,900] <0,400,0>a"));
        for other in [
            "[0,900]I <0,400,0>a",
            "[0,900]<3",
            "[0,900]<0,400>a",
            "[ti]<0,400,0>a",
            "<0,400,0>a",
        ] {
            assert!(!is_krc(other), "{other}");
        }
    }

    #[test]
    fn only_the_nearest_bracket_opens_a_group() {
        let body = "((1,2)a (b) (c(3,4)d)(5,6";
        let found = groups(body, ('(', ')'), parse_word_pair);
        let found: Vec<_> = found
            .iter()
            .map(|g| (&body[g.start..g.end], g.timing))
            .collect();
        assert_eq!(found, [("(1,2)", (1, 2)), ("(3,4)", (3, 4))]);
    }

    #[test]
    fn a_line_full_of_brackets_takes_one_pass() {
        // Looking for the closing bracket of every opening one would take hours.
        let body = format!("{})", "(".repeat(4_000_000));
        assert!(groups(&body, ('(', ')'), parse_word_pair).is_empty());
    }
}
