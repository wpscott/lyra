//! Track matching heuristics.
//!
//! Titles arrive decorated: "(Live)", "[Remastered 2011]", "feat. Someone",
//! full-width punctuation, inconsistent casing. Matching runs on a normalized
//! form that drops brackets and punctuation but keeps CJK, because that is what
//! decides whether the answer is useful.

/// Characters that separate title from artist in a file name.
const DASHES: [&str; 4] = [" - ", " – ", " — ", "-"];

/// Lowercase, drop bracketed asides, keep letters and digits.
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
    let mut chars = artist.chars().peekable();
    while let Some(ch) = chars.next() {
        let split = matches!(ch, '/' | '&' | ',' | '、' | '，' | '×' | '+' | ';')
            || (ch == ' ' && matches!(chars.peek(), Some('f') | Some('F')));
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
    out.retain(|part| !is_feature_marker(part));
    out = out.iter().map(|part| strip_feature_prefix(part)).collect();
    out.retain(|part| !part.is_empty());
    if out.is_empty() {
        out.push(artist.to_string());
    }
    out
}
/// "feat", "ft" and "featuring" join artists rather than naming one.
fn is_feature_marker(part: &str) -> bool {
    let lower = part.trim().to_lowercase();
    matches!(
        lower.as_str(),
        "feat" | "feat." | "ft" | "ft." | "featuring"
    )
}

/// Drop a leading "feat." or "ft." from a component.
fn strip_feature_prefix(part: &str) -> String {
    let lower = part.to_lowercase();
    for prefix in ["featuring", "feat.", "feat", "ft.", "ft"] {
        if lower.starts_with(prefix) {
            return part[prefix.len()..]
                .trim_start_matches([' ', '.', ':'])
                .trim()
                .to_string();
        }
    }
    part.trim().to_string()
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

/// Score a local file name against the track.
pub fn score_file(stem: &str, title: &str, artist: &str, duration_ms: Option<i64>) -> f32 {
    let score_of = |file_artist: &str, file_title: &str| {
        let title_part = title_score(title, file_title);
        let artist_part = if file_artist.is_empty() {
            0.5
        } else {
            artist_score(artist, file_artist)
        };
        combined(title_part, artist_part, duration_ms.map(|_| 0.5))
    };

    // Files are named both ways round, so score the stem as written and
    // with the halves swapped, then keep the better reading.
    match split_stem(stem) {
        Some((first, second)) => score_of(&first, &second).max(score_of(&second, &first)),
        None => score_of("", stem),
    }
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
        let good = score_file(
            "Taylor Swift - Cruel Summer",
            "Cruel Summer",
            "Taylor Swift",
            None,
        );
        let bad = score_file(
            "Someone Else - Other Song",
            "Cruel Summer",
            "Taylor Swift",
            None,
        );
        assert!(good > 0.9, "{good}");
        assert!(bad < 0.4, "{bad}");
    }

    #[test]
    fn scores_a_stem_either_way_round() {
        let normal = score_file(
            "Taylor Swift - Cruel Summer",
            "Cruel Summer",
            "Taylor Swift",
            None,
        );
        let swapped = score_file(
            "Cruel Summer - Taylor Swift",
            "Cruel Summer",
            "Taylor Swift",
            None,
        );
        assert!(normal > 0.8, "{normal}");
        assert!(swapped > 0.8, "{swapped}");
    }

    #[test]
    fn a_plain_stem_still_matches_on_the_title() {
        let score = score_file("Cruel Summer", "Cruel Summer", "Taylor Swift", None);
        assert!(score > 0.5, "{score}");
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
    fn simplify_keeps_the_title_and_drops_the_suffix() {
        assert_eq!(simplify("Cruel Summer (Live)"), "Cruel Summer");
        assert_eq!(simplify("Song - Remastered 2011"), "Song - Remastered 2011");
        assert_eq!(simplify("Song 【Live】"), "Song");
        assert_eq!(simplify("Plain"), "Plain");
    }
}
