//! Track matching heuristics.
//!
//! Titles arrive decorated: "(Live)", "[Remastered 2011]", "feat. Someone",
//! full-width punctuation, inconsistent casing. Matching runs on a normalized
//! form that drops brackets and punctuation but keeps CJK, because that is what
//! decides whether the answer is useful.

use crate::TrackKey;

#[cfg(windows)]
use crate::nls::simplified;

/// Other systems are not asked which characters are traditional ones.
#[cfg(not(windows))]
fn simplified(text: &str) -> String {
    text.to_string()
}

/// Characters that separate title from artist in a file name.
const DASHES: [&str; 4] = [" - ", " – ", " — ", "-"];

/// Drop bracketed suffixes, keeping the readable casing: a search for
/// "Cruel Summer (Live)" is worth retrying as "Cruel Summer".
pub fn simplify(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth = 0u32;
    for ch in input.chars() {
        match ch {
            '(' | '[' | '{' | '（' | '【' | '〔' => depth += 1,
            ')' | ']' | '}' | '）' | '】' | '〕' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .trim_end_matches('-')
        .trim()
        .to_string()
}

/// Lowercase, drop bracketed asides, keep letters and digits.
pub fn normalize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth = 0u32;
    for ch in input.chars() {
        match ch {
            '(' | '[' | '{' | '（' | '【' | '〔' => {
                depth += 1;
                continue;
            }
            ')' | ']' | '}' | '）' | '】' | '〕' => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        if depth > 0 {
            continue;
        }
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        } else if ch.is_whitespace() {
            out.push(' ');
        }
    }
    collapse_spaces(&out)
}

fn collapse_spaces(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_space = true;
    for ch in input.chars() {
        if ch == ' ' {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_string()
}

/// Split a file stem into `(artist, title)` when it follows `Artist - Title`.
pub fn split_stem(stem: &str) -> Option<(String, String)> {
    for dash in DASHES {
        if let Some((left, right)) = stem.split_once(dash) {
            let left = left.trim();
            let right = right.trim();
            if !left.is_empty() && !right.is_empty() {
                return Some((left.to_string(), right.to_string()));
            }
        }
    }
    None
}

/// Longer texts are not compared letter by letter: the work grows with the square
/// of the length, and the text can come from anywhere.
const MAX_COMPARED: usize = 200;

/// Whether two normalized texts are one, give or take a letter in `every`.
///
/// Spaces do not count, so "Daft Punk" is "daftpunk", and neither do accents.
pub(crate) fn nearly_equal(a: &str, b: &str, every: usize) -> bool {
    let letters = |text: &str| -> Vec<char> {
        let letters = text.chars().filter(|ch| *ch != ' ');
        letters.take(MAX_COMPARED + 1).collect()
    };
    let (a, b) = (letters(a), letters(b));
    let longer = a.len().max(b.len());
    longer <= MAX_COMPARED
        && a.len().abs_diff(b.len()) * every <= longer
        && distance(&a, &b) * every <= longer
}

/// How many letters have to be added, dropped or replaced to turn `a` into `b`.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let replaced = diagonal + usize::from(!is_one_letter(*x, *y));
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// Whether two letters are one. Accents are often left out, and then a plain letter
/// stands for whichever was meant: "Zoé" is "Zoe" and "Mỹ Tâm" is "My Tam".
fn is_one_letter(x: char, y: char) -> bool {
    let accented = |ch: char| !ch.is_ascii() && is_latin(ch);
    x == y || (accented(x) && y.is_ascii()) || (accented(y) && x.is_ascii())
}

fn is_latin(ch: char) -> bool {
    matches!(ch, '\0'..='\u{24F}' | '\u{1E00}'..='\u{1EFF}')
}

fn tokens(s: &str) -> Vec<&str> {
    s.split(' ').filter(|t| !t.is_empty()).collect()
}

/// Jaccard overlap of whitespace tokens, `0.0..=1.0`.
fn overlap(a: &str, b: &str) -> f32 {
    let a = tokens(a);
    let b = tokens(b);
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut hits = 0usize;
    for token in &a {
        if b.contains(token) {
            hits += 1;
        }
    }
    hits as f32 / a.len().max(b.len()) as f32
}

pub fn title_score(a: &str, b: &str) -> f32 {
    let a = normalize(a);
    let b = normalize(b);
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    if a.contains(&b) || b.contains(&a) {
        // "Cruel Summer" against "Cruel Summer (Live)" is a strong match, but not
        // an exact one.
        return 0.85;
    }
    overlap(&a, &b) * 0.8
}

pub fn artist_score(a: &str, b: &str) -> f32 {
    let na = normalize(a);
    let nb = normalize(b);
    if na.is_empty() || nb.is_empty() {
        return 0.0;
    }
    if na == nb {
        return 1.0;
    }

    // A whole-string containment is a signal, but a component that matches
    // exactly is stronger, so start from the weaker score.
    let mut best: f32 = if na.contains(&nb) || nb.contains(&na) {
        0.8
    } else {
        0.0
    };

    // Split the raw strings first: normalising drops the separators, and with
    // them the chance to compare one artist at a time.
    let left: Vec<String> = components(a)
        .iter()
        .map(|part| normalize(part))
        .filter(|part| !part.is_empty())
        .collect();
    let right: Vec<String> = components(b)
        .iter()
        .map(|part| normalize(part))
        .filter(|part| !part.is_empty())
        .collect();
    for l in &left {
        for r in &right {
            if l == r {
                best = best.max(1.0);
            } else if l.contains(r) || r.contains(l) {
                best = best.max(0.8);
            } else {
                best = best.max(overlap(l, r) * 0.9);
            }
        }
    }
    best.max(overlap(&na, &nb) * 0.9)
}

/// Split an artist string on the separators players and taggers use.
pub fn components(artist: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = artist.chars();
    while let Some(ch) = chars.next() {
        let split = matches!(ch, '/' | '&' | ',' | '、' | '，' | '×' | '+' | ';')
            || (ch == ' ' && after_feature_marker(chars.as_str()).is_some());
        if split {
            let piece = current.trim();
            if !piece.is_empty() {
                out.push(piece.to_string());
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }
    let piece = current.trim();
    if !piece.is_empty() {
        out.push(piece.to_string());
    }
    for part in &mut out {
        if let Some(name) = after_feature_marker(part) {
            *part = name.to_string();
        }
    }
    out.retain(|part| !part.is_empty());
    if out.is_empty() {
        out.push(artist.to_string());
    }
    out
}

/// What follows "feat.", "ft" or "featuring", when a text begins with one of them. They
/// join artists rather than naming one, and "Featherstone" is a name.
fn after_feature_marker(text: &str) -> Option<&str> {
    let end = text.find(|ch: char| !ch.is_alphabetic());
    let (word, rest) = text.split_at(end.unwrap_or(text.len()));
    let joins = matches!(word.to_lowercase().as_str(), "feat" | "ft" | "featuring");
    joins.then(|| rest.trim_start_matches([' ', '.', ':']).trim_end())
}

/// Two durations that cannot be the same recording. Files and API records are
/// rarely off by more than ten seconds when they are the same track.
pub fn duration_rejects(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() > 10_000,
        _ => false,
    }
}

pub fn duration_score(a: Option<i64>, b: Option<i64>) -> Option<f32> {
    let (a, b) = (a?, b?);
    let delta = (a - b).abs();
    Some(match delta {
        0..=2_000 => 1.0,
        2_001..=5_000 => 0.7,
        5_001..=10_000 => 0.35,
        _ => 0.0,
    })
}

/// Combined score in `0.0..=1.0`.
///
/// Title dominates, artist next, duration breaks ties. When either duration is
/// unknown the remaining weights are renormalized rather than penalizing the
/// candidate.
pub fn combined(title: f32, artist: f32, duration: Option<f32>) -> f32 {
    match duration {
        Some(d) => 0.55 * title + 0.30 * artist + 0.15 * d,
        None => (0.55 * title + 0.30 * artist) / 0.85,
    }
}

/// Score a candidate against the track we are looking for.
pub fn score_candidate(
    title: &str,
    artist: &str,
    duration_ms: Option<i64>,
    candidate_title: &str,
    candidate_artist: &str,
    candidate_duration_ms: Option<i64>,
) -> f32 {
    if duration_rejects(duration_ms, candidate_duration_ms) {
        return 0.0;
    }
    combined(
        title_score(title, candidate_title),
        artist_score(artist, candidate_artist),
        duration_score(duration_ms, candidate_duration_ms),
    )
}

/// Whether a candidate is the song being played, rather than one that shares
/// its title.
///
/// A title and a length are shared by covers, remakes and unrelated songs, so
/// the artist has to agree as well. Some names cannot be compared by spelling,
/// and then the same title at the same length has to do.
pub fn agrees(
    title: &str,
    artist: &str,
    duration_ms: Option<i64>,
    candidate_title: &str,
    candidate_artist: &str,
    candidate_duration_ms: Option<i64>,
) -> bool {
    if duration_rejects(duration_ms, candidate_duration_ms) {
        return false;
    }
    let same_title = title_score(title, candidate_title);
    if artist_score(artist, candidate_artist) >= 0.8 {
        return same_title >= 0.8;
    }
    same_title >= 1.0
        && duration_score(duration_ms, candidate_duration_ms) == Some(1.0)
        && may_be_one_artist(artist, candidate_artist)
}

/// Whether two artists may be one name written two ways.
///
/// "Jay Chou" and "周杰伦" share no letters, which says nothing against the match.
/// Nor does a name that is missing. Within one script the spelling decides, where
/// spaces, accents and traditional characters do not matter.
fn may_be_one_artist(a: &str, b: &str) -> bool {
    if is_nobody(a) || is_nobody(b) {
        return true;
    }
    let (a, b) = (simplified(&normalize(a)), simplified(&normalize(b)));
    scripts(&a) & scripts(&b) == 0 || nearly_equal(&a, &b, 4) || share_a_given_name(&a, &b)
}

/// What players and taggers write when they know no artist.
const NOBODY: [&str; 9] = [
    "",
    "unknown",
    "unknown artist",
    "va",
    "various",
    "various artists",
    "未知歌手",
    "未知艺术家",
    "群星",
];

fn is_nobody(artist: &str) -> bool {
    NOBODY.contains(&normalize(artist).as_str())
}

/// Whether two names have a character in common after the first one.
///
/// "宇多田ヒカル" is "宇多田光" to a Chinese service. The first character is the
/// family name, which says little: half of all singers share a few.
fn share_a_given_name(a: &str, b: &str) -> bool {
    let mut given = a.chars().skip(1).filter(|ch| is_han(*ch));
    given.any(|ch| b.chars().skip(1).any(|other| other == ch))
}

/// What a name is written in, as one bit each. Two names with none in common cannot be
/// compared: "あいみょん" is "爱缪" to some, and "아이유" is "李知恩" or "IU".
fn scripts(name: &str) -> u8 {
    let east_asian = |ch: char| match ch {
        _ if is_han(ch) => 1,
        '\u{3040}'..='\u{30FF}' => 2,
        '\u{AC00}'..='\u{D7AF}' => 4,
        _ => 0,
    };
    match name.chars().map(east_asian).fold(0, |all, one| all | one) {
        0 if name.chars().all(is_latin) => 8,
        0 => 16,
        // Latin letters beside them say little: "Official髭男dism" is also "Official
        // HIGE DANdism".
        some => some,
    }
}

fn is_han(ch: char) -> bool {
    matches!(ch, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}')
}

/// What the artist counts when a file does not name one.
const NO_ARTIST: f32 = 0.5;

/// Score a local file name against the track.
///
/// A file that names somebody else has another song in it, however well the title
/// fits.
pub fn score_file(stem: &str, key: &TrackKey) -> f32 {
    let reading = |artist: Option<&str>, title: &str| {
        let title = title_score(&key.title, title);
        // Too little whoever it is by. Most files in a folder end here, which is what
        // keeps a large one quick: comparing the names takes longest.
        if title == 0.0 {
            return 0.0;
        }
        let artist = artist.map_or(Some(NO_ARTIST), |named| file_artist_score(key, named));
        let duration = key.duration_ms.map(|_| 0.5);
        artist.map_or(0.0, |artist| combined(title, artist, duration))
    };
    let Some((first, second)) = split_stem(stem) else {
        return reading(None, stem);
    };

    // Files are named both ways round, so score the stem as written and
    // with the halves swapped, then keep the better reading.
    let mut best = reading(Some(&first), &second).max(reading(Some(&second), &first));
    if is_track_number(&first) {
        best = best.max(score_file(&second, key));
    }
    // A title can have a dash in it, and a browser plays "Artist - Title" by whoever
    // uploaded it.
    if normalize(&key.title).contains(&normalize(stem)) {
        best = best.max(reading(None, stem));
    }
    best
}

/// How well the artist in a file name fits, or `None` when it is somebody else.
fn file_artist_score(key: &TrackKey, named: &str) -> Option<f32> {
    let score = artist_score(&key.artist, named);
    if score >= 0.8 {
        return Some(score);
    }
    // "Frozen - Let It Go" names the album.
    let is_album = title_score(&key.album, named) >= 0.8;
    (is_album || may_be_one_artist(&key.artist, named)).then_some(score.max(NO_ARTIST))
}

/// "01", "01." or "1-01", which is the disc and the track.
fn is_track_number(part: &str) -> bool {
    part.chars()
        .all(|ch| ch.is_ascii_digit() || matches!(ch, '.' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_drops_brackets_and_punctuation() {
        assert_eq!(normalize("Cruel Summer (Live)"), "cruel summer");
        assert_eq!(normalize("Song [Remastered 2011]!"), "song");
        assert_eq!(normalize("  A   B  "), "a b");
        assert_eq!(normalize("Hello, World."), "hello world");
    }

    #[test]
    fn normalize_keeps_cjk() {
        assert_eq!(normalize("《上号！》"), "上号");
        assert_eq!(normalize("曾经的你"), "曾经的你");
    }

    #[test]
    fn split_stem_handles_common_separators() {
        assert_eq!(
            split_stem("Taylor Swift - Cruel Summer"),
            Some(("Taylor Swift".into(), "Cruel Summer".into()))
        );
        assert_eq!(
            split_stem("周杰伦 – 本草纲目"),
            Some(("周杰伦".into(), "本草纲目".into()))
        );
        assert_eq!(split_stem("NoSeparator"), None);
        assert_eq!(split_stem(" - Leading"), None);
    }

    #[test]
    fn title_scores_rank_exact_above_contains() {
        assert_eq!(title_score("Cruel Summer", "Cruel Summer"), 1.0);
        assert!(title_score("Cruel Summer", "Cruel Summer (Live)") > 0.8);
        assert!(title_score("Cruel Summer", "Summer Nights") < 0.5);
        assert_eq!(title_score("", "x"), 0.0);
    }

    #[test]
    fn artist_scores_handle_lists() {
        assert_eq!(artist_score("Taylor Swift", "taylor swift"), 1.0);
        assert!(artist_score("Taylor Swift", "Taylor Swift feat. Brendon Urie") > 0.7);
        assert_eq!(artist_score("Taylor Swift", "Someone Else"), 0.0);
    }

    #[test]
    fn duration_scores_decay() {
        assert_eq!(duration_score(Some(180_000), Some(180_500)), Some(1.0));
        assert_eq!(duration_score(Some(180_000), Some(184_000)), Some(0.7));
        assert_eq!(duration_score(Some(180_000), Some(200_000)), Some(0.0));
        assert_eq!(duration_score(None, Some(1)), None);
    }

    #[test]
    fn combined_renormalizes_without_duration() {
        let with = combined(1.0, 1.0, Some(1.0));
        let without = combined(1.0, 1.0, None);
        assert!((with - 1.0).abs() < 1e-6);
        assert!((without - 1.0).abs() < 1e-6);
    }

    #[test]
    fn file_scoring_prefers_matching_names() {
        let key = TrackKey::new("Cruel Summer", "Taylor Swift");
        let good = score_file("Taylor Swift - Cruel Summer", &key);
        let bad = score_file("Someone Else - Other Song", &key);
        assert!(good > 0.9, "{good}");
        assert!(bad < 0.4, "{bad}");
    }

    #[test]
    fn scores_a_stem_either_way_round() {
        let key = TrackKey::new("Cruel Summer", "Taylor Swift");
        let normal = score_file("Taylor Swift - Cruel Summer", &key);
        let swapped = score_file("Cruel Summer - Taylor Swift", &key);
        assert!(normal > 0.8, "{normal}");
        assert!(swapped > 0.8, "{swapped}");
    }

    #[test]
    fn a_plain_stem_still_matches_on_the_title() {
        let key = TrackKey::new("Cruel Summer", "Taylor Swift");
        let score = score_file("Cruel Summer", &key);
        assert!(score > 0.5, "{score}");
    }

    #[test]
    fn a_file_that_names_the_artist_beats_one_that_does_not() {
        let key = TrackKey::new("Cruel Summer", "Taylor Swift");
        let named = score_file("Taylor Swift - Cruel Summer", &key);
        assert!(named > score_file("Cruel Summer", &key));
    }

    /// The score a file needs, which is what the resolver asks for.
    const MIN_SCORE: f32 = 0.55;

    #[test]
    fn a_file_that_names_someone_else_is_another_song() {
        for (stem, title, artist) in [
            ("Adele - Hello", "Hello", "Lionel Richie"),
            ("Hello - Adele", "Hello", "Lionel Richie"),
            ("Adele-Hello", "Hello", "Lionel Richie"),
            ("01 - Adele - Hello", "Hello", "Lionel Richie"),
            ("1-01 - Adele - Hello", "Hello", "Lionel Richie"),
            ("Adele - 25 - 01 - Hello", "Hello", "Lionel Richie"),
            ("The Black Keys - Hurt", "Hurt", "The Black Crowes"),
            // The family name is all they share.
            ("周深 - 朋友", "朋友", "周华健"),
            ("아이유 - 좋은 날", "좋은 날", "아이브"),
            ("Mỹ Tâm - Hello", "Hello", "Sơn Tùng"),
        ] {
            let mut key = TrackKey::new(title, artist);
            for duration_ms in [None, Some(200_000)] {
                key.duration_ms = duration_ms;
                let score = score_file(stem, &key);
                assert!(score < MIN_SCORE, "{stem} for {artist}: {score}");
            }
        }
    }

    #[test]
    fn a_file_named_in_some_other_way_is_still_the_song() {
        for (stem, title, artist, album) in [
            ("Adele - Hello", "Hello", "Adele", ""),
            ("Hello", "Hello", "Lionel Richie", ""),
            ("01 - Hello", "Hello", "Adele", ""),
            ("01. Hello", "Hello", "Adele", ""),
            ("01 - Adele - Hello", "Hello", "Adele", ""),
            ("1-01 - Adele - Hello", "Hello", "Adele", ""),
            ("99 - Toto", "99", "Toto", ""),
            ("311 - Amber", "Amber", "311", ""),
            // One name, spelled another way.
            ("Beyonce - Halo", "Halo", "Beyoncé", ""),
            ("Jay Z - 99 Problems", "99 Problems", "JAY-Z", ""),
            ("周杰伦 - 稻香", "稻香", "Jay Chou", ""),
            ("宇多田光 - First Love", "First Love", "宇多田ヒカル", ""),
            ("Zoe - Luna", "Luna", "Zoé", ""),
            ("My Tam - Hello", "Hello", "Mỹ Tâm", ""),
            ("2011.05.21 - Hello", "Hello", "Adele", ""),
            ("Кино - Группа крови", "Группа крови", "Kino", ""),
            // No name at all.
            ("Various Artists - Hello", "Hello", "Adele", ""),
            ("Adele - Hello", "Hello", "未知艺术家", ""),
            ("Adele - Hello", "Hello", "", ""),
            // An album.
            (
                "Thriller - 05 - Beat It",
                "Beat It",
                "Michael Jackson",
                "Thriller",
            ),
            (
                "Let It Go - Frozen",
                "Let It Go",
                "Idina Menzel",
                "Frozen (Deluxe)",
            ),
            // A dash in the title, or the artist in it.
            ("X-Ray", "X-Ray", "Somebody", ""),
            (
                "Adele - Hello",
                "Adele - Hello (Official Video)",
                "Uploader",
                "",
            ),
            (
                "Adele - Hello",
                "Adele - Hello Official Video",
                "Uploader",
                "",
            ),
        ] {
            let mut key = TrackKey::new(title, artist);
            key.album = album.into();
            for duration_ms in [None, Some(200_000)] {
                key.duration_ms = duration_ms;
                let score = score_file(stem, &key);
                assert!(score >= MIN_SCORE, "{stem} for {artist}: {score}");
            }
        }
    }

    #[test]
    #[cfg(windows)]
    fn traditional_and_simplified_names_are_one_artist() {
        // Not one character of it is the same in both.
        assert!(may_be_one_artist("張國榮", "张国荣"));
        let key = TrackKey::new("Monica", "张国荣");
        assert!(score_file("張國榮 - Monica", &key) >= MIN_SCORE);
        assert!(!may_be_one_artist("張國榮", "张学友"));
    }

    #[test]
    fn names_in_different_scripts_cannot_be_compared() {
        for (a, b) in [
            ("Jay Chou", "周杰伦"),
            ("Kino", "Кино"),
            ("あいみょん", "爱缪"),
            ("아이유", "李知恩"),
            ("아이유", "あいみょん"),
            ("Виктор Цой", "빅토르 최"),
            ("Виктор Цой", "ヴィクトル・ツォイ"),
            ("Official髭男dism", "OFFICIAL HIGE DANDISM"),
        ] {
            assert!(may_be_one_artist(a, b), "{a} and {b}");
            assert!(may_be_one_artist(b, a), "{b} and {a}");
        }
        for (a, b) in [
            ("宇多田ヒカル", "椎名林檎"),
            ("あいみょん", "まふまふ"),
            ("아이유", "태연"),
            ("Кино", "Сплин"),
            ("Mỹ Tâm", "Coldplay"),
            // The given name of one is the family name of the other.
            ("李文林", "林俊杰"),
            // Kana are in too many names to say anything.
            ("浜崎あゆみ", "中島みゆき"),
        ] {
            assert!(!may_be_one_artist(a, b), "{a} and {b}");
            assert!(!may_be_one_artist(b, a), "{b} and {a}");
        }
    }

    #[test]
    fn artist_components_split_on_the_usual_separators() {
        assert_eq!(components("A / B"), vec!["A", "B"]);
        assert_eq!(components("A & B"), vec!["A", "B"]);
        assert_eq!(components("A、B"), vec!["A", "B"]);
        assert_eq!(components("A feat. B"), vec!["A", "B"]);
        assert_eq!(components("A"), vec!["A"]);
    }

    #[test]
    fn a_name_is_not_cut_at_an_f() {
        // One word in common does not make them one artist.
        for (title, a, b) in [
            ("Heartless", "The Fray", "The Weeknd"),
            ("Ghost", "Ella Fitzgerald", "Ella Henderson"),
        ] {
            assert!(!agrees(title, a, None, title, b, None), "{a} and {b}");
            assert!(!agrees(title, b, None, title, a, None), "{b} and {a}");
        }
        for name in [
            "Pink Floyd",
            "The Fray",
            "Ella Fitzgerald",
            "Featherstone",
            "FTampa",
            "Ft",
        ] {
            assert_eq!(components(name), vec![name]);
        }
        assert_eq!(components("A feat."), vec!["A"]);
        for joined in [
            "A Feat B",
            "A ft. B",
            "A ft.B",
            "A featuring B",
            "A & feat. B",
        ] {
            assert_eq!(components(joined), vec!["A", "B"], "{joined}");
        }
    }

    #[test]
    fn a_player_that_lists_every_artist_still_matches_one_of_them() {
        let score = artist_score("Daryl Hall & John Oates", "Daryl Hall");
        assert!(score > 0.9, "{score}");
        let score = artist_score("米津玄師 / 菅田将暉", "菅田将暉");
        assert!(score > 0.9, "{score}");
    }

    #[test]
    fn a_duration_far_off_rejects_the_candidate() {
        let close = score_candidate(
            "Song",
            "Artist",
            Some(200_000),
            "Song",
            "Artist",
            Some(201_000),
        );
        let far = score_candidate(
            "Song",
            "Artist",
            Some(200_000),
            "Song",
            "Artist",
            Some(260_000),
        );
        assert!(close > 0.95, "{close}");
        assert_eq!(far, 0.0, "{far}");
    }

    #[test]
    fn a_right_title_with_the_wrong_artist_scores_lower_than_a_full_match() {
        let full = score_candidate(
            "Cruel Summer",
            "Taylor Swift",
            Some(178_000),
            "Cruel Summer",
            "Taylor Swift",
            Some(178_500),
        );
        let wrong = score_candidate(
            "Cruel Summer",
            "Taylor Swift",
            Some(178_000),
            "Cruel Summer",
            "Someone Else",
            Some(178_500),
        );
        assert!(full > 0.95, "{full}");
        assert!(wrong < full - 0.2, "{wrong} against {full}");
    }

    #[test]
    fn a_namesake_by_another_artist_does_not_agree() {
        let agrees = |artist: &str, duration: i64| {
            super::agrees(
                "Cruel Summer",
                "Taylor Swift",
                Some(178_000),
                "Cruel Summer",
                artist,
                Some(duration),
            )
        };
        assert!(agrees("Taylor Swift", 178_500));
        assert!(agrees("Taylor Swift feat. Someone", 184_000));
        // It still scores above the threshold on its title alone.
        assert!(!agrees("Bananarama", 183_000));
        assert!(!agrees("Bananarama", 178_000));
        assert!(!agrees("Taylor Swift", 240_000));
    }

    #[test]
    fn a_name_in_another_script_agrees_on_title_and_length() {
        let agrees = |artist: &str, candidate: &str, duration: Option<i64>| {
            super::agrees("稻香", artist, Some(223_000), "稻香", candidate, duration)
        };
        assert!(agrees("Jay Chou", "周杰伦", Some(223_500)));
        assert!(agrees("周杰倫", "周杰伦", Some(223_500)), "traditional");
        assert!(
            agrees("周杰伦", "", Some(223_500)),
            "no artist to contradict"
        );

        assert!(
            !agrees("Jay Chou", "周杰伦", Some(229_000)),
            "another length"
        );
        assert!(!agrees("Jay Chou", "周杰伦", None), "an unknown length");
        assert!(!agrees("周杰伦", "王力宏", Some(223_500)), "another artist");
        assert!(!agrees("周杰伦", "周深", Some(223_500)), "a namesake");
        assert!(!agrees("Jay Chou", "Cover Band", Some(223_500)));
        let similar = |artist: &str| {
            super::agrees(
                "稻香",
                "周杰伦",
                Some(223_000),
                "稻香 伴奏",
                artist,
                Some(223_500),
            )
        };
        assert!(similar("周杰伦"));
        assert!(!similar("Jay Chou"), "and not even the same title");

        // The same script, give or take an accent.
        assert!(agrees("Beyoncé", "Beyonce", Some(223_500)));
        assert!(!agrees("Beyoncé", "Beyonce", Some(229_000)));
    }

    #[test]
    fn distances_count_letters() {
        let distance = |a: &str, b: &str| {
            let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
            assert_eq!(super::distance(&a, &b), super::distance(&b, &a));
            super::distance(&a, &b)
        };
        assert_eq!(distance("", ""), 0);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("kitten", "sitting"), 3);
        assert_eq!(distance("beyoncé", "beyonce"), 0, "accents do not count");
        assert_eq!(distance("周杰倫", "周杰伦"), 1);
    }

    #[test]
    fn texts_are_nearly_equal_up_to_a_share_of_their_letters() {
        assert!(nearly_equal("daft punk", "daftpunk", 4));
        assert!(nearly_equal("b o b", "bob", 4), "spaces do not count");
        assert!(nearly_equal("zoé", "zoe", 4), "nor do accents");
        assert!(nearly_equal("zoe", "zoé", 4));
        assert!(!nearly_equal("zoé", "zoë", 4), "unless both have one");
        assert!(!nearly_equal("зоя", "zoe", 4));
        assert!(nearly_equal("abcd", "abcx", 4), "one in four");
        assert!(!nearly_equal("abc", "abx", 4), "one in three");
        assert!(nearly_equal("abc", "abx", 3));
        assert!(!nearly_equal("abc", "abcdef", 3), "another length");
        let long = "a".repeat(MAX_COMPARED);
        assert!(nearly_equal(&long, &long, 4));
        let longer = format!("{long}a");
        assert!(!nearly_equal(&longer, &longer, 4), "too long to compare");
    }

    #[test]
    fn simplify_keeps_the_title_and_drops_the_suffix() {
        assert_eq!(simplify("Cruel Summer (Live)"), "Cruel Summer");
        assert_eq!(simplify("Song - Remastered 2011"), "Song - Remastered 2011");
        assert_eq!(simplify("Song 【Live】"), "Song");
        assert_eq!(simplify("Plain"), "Plain");
    }
}
