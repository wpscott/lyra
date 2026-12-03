//! Local lyric folders.
//!
//! A folder of `Artist - Title.lrc` files is the most reliable source: it is the
//! one case where the user has already told us which lyrics belong to which
//! track. Matching is on the file name, using the same heuristics as the online
//! path.

use std::path::{Path, PathBuf};

use crate::matcher;
use crate::TrackKey;

/// How deep to walk and how many files to consider.
const MAX_DEPTH: u32 = 3;
const MAX_FILES: usize = 5_000;

/// What a lyric file is called, best first: word timing beats a time per line, and
/// a text file may be anything.
const EXTENSIONS: [&str; 8] = ["ttml", "qrc", "krc", "yrc", "syl", "lrc", "lines", "txt"];

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub path: PathBuf,
    pub score: f32,
}

/// The files in `dir` that score at least `min_score`, best first.
pub fn find(dir: &Path, key: &TrackKey, min_score: f32) -> Vec<Hit> {
    let mut files = Vec::new();
    walk(dir, 0, &mut files);
    let mut hits: Vec<Hit> = files
        .into_iter()
        .filter_map(|path| {
            let score = matcher::score_file(path.file_stem()?.to_str()?, key);
            (score >= min_score).then_some(Hit { path, score })
        })
        .collect();
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| rank(&a.path).cmp(&rank(&b.path)))
            .then_with(|| a.path.cmp(&b.path))
    });
    hits
}

/// The place of a file's extension in [`EXTENSIONS`], or `None` when it is no lyric.
fn rank(path: &Path) -> Option<usize> {
    let extension = path.extension()?.to_str()?;
    EXTENSIONS
        .iter()
        .position(|known| known.eq_ignore_ascii_case(extension))
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_FILES {
            return;
        }
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            walk(&path, depth + 1, out);
        } else if kind.is_file() && rank(&path).is_some() {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn setup(tag: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("local-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("nested")).unwrap();
        fs::write(dir.join("Taylor Swift - Cruel Summer.lrc"), "[00:01.00]x").unwrap();
        fs::write(dir.join("Someone Else - Other Song.lrc"), "[00:01.00]y").unwrap();
        fs::write(
            dir.join("nested")
                .join("Taylor Swift - Cruel Summer (Live).lrc"),
            "[00:01.00]z",
        )
        .unwrap();
        fs::write(dir.join("notes.md"), "ignore me").unwrap();
        dir
    }

    fn key() -> TrackKey {
        TrackKey {
            title: "Cruel Summer".into(),
            artist: "Taylor Swift".into(),
            album: String::new(),
            duration_ms: None,
        }
    }

    #[test]
    fn finds_the_matching_file() {
        let dir = setup("find");
        let hits = find(&dir, &key(), 0.6);
        let hit = hits.first().expect("expected a match");
        assert!(hit.path.to_string_lossy().contains("Cruel Summer"));
        assert!(hit.score > 0.8, "{}", hit.score);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn walks_subdirectories() {
        let dir = setup("nested");
        let only_nested = dir.join("nested");
        let hits = find(&dir, &key(), 0.6);
        assert!(hits.iter().any(|hit| hit.path.starts_with(&only_nested)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignores_non_lyric_files() {
        let dir = setup("ext");
        let hits = find(&dir, &key(), 0.0);
        assert!(!hits.is_empty());
        assert!(hits
            .iter()
            .all(|hit| hit.path.extension().unwrap() == "lrc"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn of_two_files_for_one_song_the_one_with_word_timing_comes_first() {
        let dir = setup("rank");
        for extension in ["txt", "KRC", "ttml"] {
            let name = format!("Taylor Swift - Cruel Summer.{extension}");
            fs::write(dir.join(name), "x").unwrap();
        }
        let hits = find(&dir, &key(), 0.6);
        let extensions: Vec<_> = hits
            .iter()
            .map(|hit| hit.path.extension().unwrap().to_str().unwrap())
            .collect();
        // The live version is the second one called "lrc": brackets do not count.
        assert_eq!(extensions, ["ttml", "KRC", "lrc", "lrc", "txt"]);

        // The name still matters most, and this one leaves out the artist.
        fs::write(dir.join("Cruel Summer.ttml"), "x").unwrap();
        let hits = find(&dir, &key(), 0.6);
        assert_eq!(hits.len(), 6);
        assert_eq!(hits[5].path, dir.join("Cruel Summer.ttml"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn returns_none_below_threshold() {
        let dir = setup("threshold");
        let other = TrackKey {
            title: "Completely Different".into(),
            artist: "Nobody".into(),
            album: String::new(),
            duration_ms: None,
        };
        assert!(find(&dir, &other, 0.6).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_directory_is_not_a_crash() {
        assert!(find(Path::new("Z:\\definitely-not-here"), &key(), 0.6).is_empty());
    }
}
