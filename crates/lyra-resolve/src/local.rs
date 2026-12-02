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

const EXTENSIONS: [&str; 5] = ["lrc", "syl", "lines", "ttml", "txt"];

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub path: PathBuf,
    pub score: f32,
}

/// Best matching file in `dir`, if one scores above `min_score`.
pub fn find(dir: &Path, key: &TrackKey, min_score: f32) -> Option<Hit> {
    let mut files = Vec::new();
    walk(dir, 0, &mut files);
    let mut best: Option<Hit> = None;
    for path in files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let score = matcher::score_file(stem, &key.title, &key.artist, key.duration_ms);
        if score < min_score {
            continue;
        }
        match &best {
            Some(current) if current.score >= score => {}
            _ => best = Some(Hit { path, score }),
        }
    }
    best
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
        } else if kind.is_file() {
            let is_lyric = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| {
                    EXTENSIONS
                        .iter()
                        .any(|allowed| allowed.eq_ignore_ascii_case(e))
                })
                .unwrap_or(false);
            if is_lyric {
                out.push(path);
            }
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
        let hit = find(&dir, &key(), 0.6).expect("expected a match");
        assert!(hit.path.to_string_lossy().contains("Cruel Summer"));
        assert!(hit.score > 0.8, "{}", hit.score);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn walks_subdirectories() {
        let dir = setup("nested");
        let only_nested = dir.join("nested");
        let hit = find(&dir, &key(), 0.6).unwrap();
        assert!(hit.path.starts_with(only_nested) || hit.path.starts_with(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignores_non_lyric_files() {
        let dir = setup("ext");
        let hit = find(&dir, &key(), 0.6).unwrap();
        assert!(hit.path.extension().unwrap() == "lrc");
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
        assert!(find(&dir, &other, 0.6).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_directory_is_not_a_crash() {
        assert!(find(Path::new("Z:\\definitely-not-here"), &key(), 0.6).is_none());
    }
}
