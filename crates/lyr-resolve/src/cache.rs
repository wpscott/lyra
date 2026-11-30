//! On-disk lyric cache.
//!
//! One file per track, named by a hash of the normalized identity. Files hold
//! the raw lyric text so a cached entry parses exactly like a downloaded one.

use std::fs;
use std::path::{Path, PathBuf};

use crate::matcher::normalize;
use crate::TrackKey;

/// FNV-1a over the normalized identity.
pub fn hash(key: &TrackKey) -> u64 {
    let mut value: u64 = 0xcbf2_9ce4_8422_2325;
    let identity = format!(
        "{}|{}|{}",
        normalize(&key.title),
        normalize(&key.artist),
        key.duration_ms.unwrap_or(0) / 1000
    );
    for byte in identity.as_bytes() {
        value ^= u64::from(*byte);
        value = value.wrapping_mul(0x0000_0100_0000_01b3);
    }
    value
}

/// First writable cache location, probing the usual profile directories.
///
/// Locked-down profiles deny writes to `%LOCALAPPDATA%`, so the fallback chain
/// goes `LOCALAPPDATA` -> `APPDATA` -> `TEMP`. Returns `None` when none can be
/// created, which disables caching instead of failing the lookup.
pub fn default_dir() -> Option<PathBuf> {
    for variable in ["LOCALAPPDATA", "APPDATA", "TEMP"] {
        let Some(base) = std::env::var_os(variable) else { continue };
        let dir = PathBuf::from(base).join("lyric-overlay").join("lyrics");
        if fs::create_dir_all(&dir).is_ok() {
            return Some(dir);
        }
    }
    None
}

pub fn path_for(dir: &Path, hash: u64) -> PathBuf {
    dir.join(format!("{hash:016x}.lrc"))
}

pub fn read(dir: &Path, hash: u64) -> Option<String> {
    fs::read_to_string(path_for(dir, hash)).ok().filter(|text| !text.trim().is_empty())
}

pub fn write(dir: &Path, hash: u64, text: &str) -> std::io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let path = path_for(dir, hash);
    // Write through a temporary file so a crash cannot leave a half file that
    // would parse as a truncated lyric.
    let temp = path.with_extension("tmp");
    fs::write(&temp, text)?;
    fs::rename(&temp, &path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        // The system temp directory is unreliable in this environment; the
        // workspace target directory always is.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("cache-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn key(title: &str, duration: Option<i64>) -> TrackKey {
        TrackKey { title: title.into(), artist: "A".into(), album: String::new(), duration_ms: duration }
    }

    #[test]
    fn default_dir_is_creatable_or_none() {
        // Whatever this machine allows, the returned path must be usable.
        match default_dir() {
            Some(dir) => {
                assert!(dir.ends_with("lyrics"));
                assert!(dir.exists());
            }
            None => eprintln!("no writable cache directory on this profile"),
        }
    }

    #[test]
    fn round_trips_a_file() {
        let dir = temp_dir("roundtrip");
        let hash = hash(&key("Song", Some(1000)));
        assert!(read(&dir, hash).is_none());
        write(&dir, hash, "[00:01.00]hi").unwrap();
        assert_eq!(read(&dir, hash).as_deref(), Some("[00:01.00]hi"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_ignores_case_and_album() {
        let a = TrackKey { title: "Song".into(), artist: "A".into(), album: "X".into(), duration_ms: Some(1000) };
        let b = TrackKey { title: "song".into(), artist: "a".into(), album: "Y".into(), duration_ms: Some(1400) };
        assert_eq!(hash(&a), hash(&b));
    }

    #[test]
    fn hash_changes_with_duration() {
        assert_ne!(hash(&key("Song", Some(1000))), hash(&key("Song", Some(200_000))));
    }

    #[test]
    fn empty_files_are_treated_as_missing() {
        let dir = temp_dir("empty");
        let hash = hash(&key("Song", None));
        write(&dir, hash, "   \n").unwrap();
        assert!(read(&dir, hash).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
