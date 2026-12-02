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
    default_dir_in(&["lyrics"])
}

/// The OBS plugin's own cache, beside the standalone one but separate.
///
/// The plugin and the desktop overlay are different programs with different
/// lifetimes, and a lyric repaired in one should not silently change the other,
/// so each keeps its own 1000-track cache.
pub fn obs_dir() -> Option<PathBuf> {
    default_dir_in(&["obs", "lyrics"])
}

fn default_dir_in(sub: &[&str]) -> Option<PathBuf> {
    for variable in ["LOCALAPPDATA", "APPDATA", "TEMP"] {
        let Some(base) = std::env::var_os(variable) else {
            continue;
        };
        let mut dir = PathBuf::from(base).join("lyric-overlay");
        for part in sub {
            dir = dir.join(part);
        }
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
    fs::read_to_string(path_for(dir, hash))
        .ok()
        .filter(|text| !text.trim().is_empty())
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
        TrackKey {
            title: title.into(),
            artist: "A".into(),
            album: String::new(),
            duration_ms: duration,
        }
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
        let a = TrackKey {
            title: "Song".into(),
            artist: "A".into(),
            album: "X".into(),
            duration_ms: Some(1000),
        };
        let b = TrackKey {
            title: "song".into(),
            artist: "a".into(),
            album: "Y".into(),
            duration_ms: Some(1400),
        };
        assert_eq!(hash(&a), hash(&b));
    }

    #[test]
    fn hash_changes_with_duration() {
        assert_ne!(
            hash(&key("Song", Some(1000))),
            hash(&key("Song", Some(200_000)))
        );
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

/// A bounded, persistent cache of resolved lyrics.
///
/// The files hold the raw document, so a cached entry parses exactly like a
/// downloaded one; the index holds the identity, where it came from and when it
/// was last used, which is what makes the bound least-recently-used rather than
/// "whatever was written last". Both survive a restart.
pub struct DiskCache {
    dir: PathBuf,
    capacity: usize,
    index: Index,
    dirty: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
struct Index {
    version: u32,
    /// Monotonic counter rather than a clock, so a timezone or a bad system
    /// clock cannot reorder the cache.
    clock: u64,
    entries: Vec<Meta>,
    /// Tracks whose match was marked wrong, with the exact document to avoid.
    #[serde(default)]
    blocked: Vec<Block>,
}

/// One document the user marked as a wrong match.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
struct Block {
    hash: String,
    /// Kept here as well as in the entry, because forgetting the entry removes
    /// the only other copy of the identity.
    title: String,
    artist: String,
    source: String,
    detail: String,
    /// The refused document itself, so a corrected one is not refused too.
    /// Empty on entries written before the field existed.
    #[serde(default)]
    digest: String,
}

/// A short fingerprint of a document: enough to tell one revision from another.
pub fn digest(text: &str) -> String {
    let mut value: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        value ^= u64::from(*byte);
        value = value.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{value:016x}")
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
struct Meta {
    hash: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: Option<i64>,
    source: String,
    detail: String,
    used: u64,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            version: 1,
            clock: 0,
            entries: Vec::new(),
            blocked: Vec::new(),
        }
    }
}

impl DiskCache {
    /// Open a cache directory, keeping at most `capacity` tracks.
    ///
    /// A missing or unreadable index is treated as empty: a corrupt cache costs
    /// a refetch, never a failed lookup.
    pub fn open(dir: impl Into<PathBuf>, capacity: usize) -> DiskCache {
        let dir = dir.into();
        let index = fs::read_to_string(dir.join("index.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Index>(&text).ok())
            .filter(|index| index.version == 1)
            .unwrap_or_default();
        let mut cache = DiskCache {
            dir,
            capacity,
            index,
            dirty: false,
        };
        cache.prune_missing();
        cache.enforce_capacity();
        cache
    }

    pub fn len(&self) -> usize {
        self.index.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.entries.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// The document and where it came from, bumping its use.
    pub fn get(&mut self, key: &TrackKey) -> Option<(String, String, String)> {
        let hash = hash(key).to_string();
        let position = self
            .index
            .entries
            .iter()
            .position(|meta| meta.hash == hash)?;
        let text = read(&self.dir, hash_of(key))?;

        self.index.clock += 1;
        let clock = self.index.clock;
        let meta = &mut self.index.entries[position];
        meta.used = clock;
        let (source, detail) = (meta.source.clone(), meta.detail.clone());
        self.dirty = true;
        self.flush();
        Some((text, source, detail))
    }

    /// Store a document, evicting the least recently used track if needed.
    pub fn put(&mut self, key: &TrackKey, source: &str, detail: &str, text: &str) {
        if self.capacity == 0 {
            return;
        }
        let hash = hash(key).to_string();
        self.index.clock += 1;
        let clock = self.index.clock;

        match self.index.entries.iter_mut().find(|meta| meta.hash == hash) {
            Some(meta) => {
                meta.used = clock;
                meta.source = source.to_string();
                meta.detail = detail.to_string();
            }
            None => self.index.entries.push(Meta {
                hash: hash.clone(),
                title: key.title.clone(),
                artist: key.artist.clone(),
                album: key.album.clone(),
                duration_ms: key.duration_ms,
                source: source.to_string(),
                detail: detail.to_string(),
                used: clock,
            }),
        }

        if let Err(error) = write(&self.dir, hash_of(key), text) {
            // A failed write costs a refetch, not a failed lookup.
            let _ = error;
            self.index.entries.retain(|meta| meta.hash != hash);
            return;
        }
        self.dirty = true;
        self.enforce_capacity();
        self.flush();
    }

    /// Write the index if anything changed.
    pub fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        if let Ok(text) = serde_json::to_string(&self.index) {
            let path = self.dir.join("index.json");
            let temp = path.with_extension("tmp");
            if fs::write(&temp, text).is_ok() {
                let _ = fs::rename(&temp, &path);
            }
        }
    }

    /// Drop entries whose file vanished, which a user may have deleted.
    fn prune_missing(&mut self) {
        let dir = self.dir.clone();
        let before = self.index.entries.len();
        self.index.entries.retain(|meta| {
            meta.hash
                .parse::<u64>()
                .map(|hash| path_for(&dir, hash).exists())
                .unwrap_or(false)
        });
        if self.index.entries.len() != before {
            self.dirty = true;
            self.flush();
        }
    }

    /// Evict the least recently used tracks until the bound holds.
    fn enforce_capacity(&mut self) {
        while self.index.entries.len() > self.capacity {
            let Some((position, _)) = self
                .index
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, meta)| meta.used)
            else {
                break;
            };
            let meta = self.index.entries.remove(position);
            if let Ok(hash) = meta.hash.parse::<u64>() {
                let _ = fs::remove_file(path_for(&self.dir, hash));
            }
            self.dirty = true;
        }
    }
}

impl DiskCache {
    /// Forget one track: its entry, its file, and any block recorded for it.
    pub fn remove(&mut self, key: &TrackKey) -> bool {
        let hash = hash(key).to_string();
        let before = self.index.entries.len();
        self.index.entries.retain(|meta| meta.hash != hash);
        let removed = self.index.entries.len() != before;

        let blocked_before = self.index.blocked.len();
        self.index.blocked.retain(|block| block.hash != hash);

        let file = path_for(&self.dir, hash_of(key));
        if file.exists() {
            let _ = fs::remove_file(&file);
        }
        if removed || self.index.blocked.len() != blocked_before {
            self.dirty = true;
            self.flush();
        }
        removed
    }

    /// Remember that a document was the wrong match for this track.
    ///
    /// The digest is what makes the refusal narrow: if the source later fixes
    /// the lyric the document changes, so the block stops applying on its own.
    pub fn block(&mut self, key: &TrackKey, source: &str, detail: &str, document: &str) {
        let hash = hash(key).to_string();
        let block = Block {
            hash: hash.clone(),
            title: key.title.clone(),
            artist: key.artist.clone(),
            source: source.to_string(),
            detail: detail.to_string(),
            digest: if document.is_empty() {
                String::new()
            } else {
                digest(document)
            },
        };
        if self.index.blocked.contains(&block) {
            return;
        }
        self.index.blocked.push(block);
        self.dirty = true;
        self.flush();
    }

    /// Whether this exact document was marked wrong for this track.
    ///
    /// A document with different bytes is not refused: that is a revision, and
    /// revisions are exactly what a refusal should not outlive.
    pub fn is_blocked(&self, key: &TrackKey, source: &str, detail: &str, document: &str) -> bool {
        let hash = hash(key).to_string();
        let current = if document.is_empty() {
            String::new()
        } else {
            digest(document)
        };
        self.index.blocked.iter().any(|block| {
            block.hash == hash
                && block.source == source
                && block.detail == detail
                && (block.digest.is_empty() || current.is_empty() || block.digest == current)
        })
    }

    /// Clear every refusal for this track, so its sources are trusted again.
    pub fn allow_matching(&mut self, needle: &str) -> Vec<(String, String)> {
        let needle = needle.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let before = self.index.blocked.len();
        let mut allowed = Vec::new();
        self.index.blocked.retain(|block| {
            let identity = format!("{} - {}", block.title, block.artist).to_lowercase();
            let swapped = format!("{} - {}", block.artist, block.title).to_lowercase();
            let matches = identity.contains(&needle) || swapped.contains(&needle);
            if matches {
                allowed.push((block.title.clone(), block.artist.clone()));
            }
            !matches
        });
        if self.index.blocked.len() != before {
            self.dirty = true;
            self.flush();
        }
        allowed
    }

    /// Every track currently blocked, as `(source, detail)`.
    pub fn blocked_for(&self, key: &TrackKey) -> Vec<(String, String)> {
        let hash = hash(key).to_string();
        self.index
            .blocked
            .iter()
            .filter(|block| block.hash == hash)
            .map(|block| (block.source.clone(), block.detail.clone()))
            .collect()
    }
}

impl DiskCache {
    /// Every entry, as `(title, artist, source, detail)`.
    pub fn entries(&self) -> Vec<(String, String, String, String)> {
        let mut out: Vec<_> = self
            .index
            .entries
            .iter()
            .map(|meta| {
                (
                    meta.title.clone(),
                    meta.artist.clone(),
                    meta.source.clone(),
                    meta.detail.clone(),
                )
            })
            .collect();
        out.sort();
        out
    }

    /// Forget every track whose title or artist contains `needle`.
    ///
    /// The hash includes the duration, so a user who only knows the title
    /// cannot address a file directly; this matches on the identity the index
    /// stores and deletes the file behind each hit.
    pub fn remove_matching(&mut self, needle: &str) -> Vec<(String, String)> {
        let needle = needle.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let doomed: Vec<Meta> = self
            .index
            .entries
            .iter()
            .filter(|meta| {
                let identity = format!("{} - {}", meta.title, meta.artist).to_lowercase();
                let swapped = format!("{} - {}", meta.artist, meta.title).to_lowercase();
                identity.contains(&needle) || swapped.contains(&needle)
            })
            .cloned()
            .collect();

        let mut removed = Vec::new();
        for meta in doomed {
            self.index.entries.retain(|other| other.hash != meta.hash);
            if let Ok(hash) = meta.hash.parse::<u64>() {
                let _ = fs::remove_file(path_for(&self.dir, hash));
            }
            // The document that was about to be served is the one to avoid, so
            // forgetting without this would fetch exactly the same match again.
            if !meta.source.is_empty() {
                let block = Block {
                    hash: meta.hash.clone(),
                    title: meta.title.clone(),
                    artist: meta.artist.clone(),
                    source: meta.source.clone(),
                    detail: meta.detail.clone(),
                    digest: String::new(),
                };
                if !self.index.blocked.contains(&block) {
                    self.index.blocked.push(block);
                }
            }
            removed.push((meta.title, meta.artist));
            self.dirty = true;
        }
        if !removed.is_empty() {
            self.flush();
        }
        removed
    }

    /// Every track marked as a wrong match, as `(title, artist, source, detail)`.
    pub fn rejected(&self) -> Vec<(String, String, String, String)> {
        self.index
            .blocked
            .iter()
            .map(|block| {
                (
                    block.title.clone(),
                    block.artist.clone(),
                    block.source.clone(),
                    block.detail.clone(),
                )
            })
            .collect()
    }
}

fn hash_of(key: &TrackKey) -> u64 {
    hash(key)
}

#[cfg(test)]
mod disk_tests {
    use super::*;

    /// The repository's own target directory: the system temp folder is not
    /// writable in every configuration these tests run under.
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("cache-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn key(title: &str) -> TrackKey {
        TrackKey {
            title: title.to_string(),
            artist: "artist".to_string(),
            album: String::new(),
            duration_ms: Some(200_000),
        }
    }

    #[test]
    fn a_stored_track_survives_a_restart() {
        let dir = temp_dir("restart");
        {
            let mut cache = DiskCache::open(&dir, 10);
            cache.put(&key("one"), "qq music qrc", "detail", "[00:01.00]one\n");
            assert_eq!(cache.len(), 1);
        }
        // A fresh process opens the same directory.
        let mut cache = DiskCache::open(&dir, 10);
        let (text, source, detail) = cache.get(&key("one")).expect("still cached");
        assert_eq!(text, "[00:01.00]one\n");
        assert_eq!(source, "qq music qrc");
        assert_eq!(detail, "detail");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_bound_evicts_the_least_recently_used_file() {
        let dir = temp_dir("bound");
        let mut cache = DiskCache::open(&dir, 2);
        cache.put(&key("a"), "s", "d", "[00:01.00]a\n");
        cache.put(&key("b"), "s", "d", "[00:01.00]b\n");
        // Touch a, so b is the oldest.
        assert!(cache.get(&key("a")).is_some());
        cache.put(&key("c"), "s", "d", "[00:01.00]c\n");

        assert_eq!(cache.len(), 2);
        assert!(cache.get(&key("a")).is_some(), "recently used survived");
        assert!(cache.get(&key("b")).is_none(), "oldest was dropped");
        assert!(
            !path_for(&dir, hash(&key("b"))).exists(),
            "its file is gone too"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_index_costs_a_refetch_not_a_failure() {
        let dir = temp_dir("corrupt");
        fs::write(dir.join("index.json"), "{not json").unwrap();
        let cache = DiskCache::open(&dir, 10);
        assert!(cache.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_entry_whose_file_vanished_is_dropped() {
        let dir = temp_dir("prune");
        {
            let mut cache = DiskCache::open(&dir, 10);
            cache.put(&key("gone"), "s", "d", "[00:01.00]x\n");
        }
        fs::remove_file(path_for(&dir, hash(&key("gone")))).unwrap();
        let cache = DiskCache::open(&dir, 10);
        assert!(cache.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn storing_the_same_track_twice_keeps_one_entry() {
        let dir = temp_dir("twice");
        let mut cache = DiskCache::open(&dir, 10);
        cache.put(&key("a"), "s1", "d1", "[00:01.00]a\n");
        cache.put(&key("a"), "s2", "d2", "[00:02.00]b\n");
        assert_eq!(cache.len(), 1);
        let (text, source, _) = cache.get(&key("a")).expect("cached");
        assert_eq!(text, "[00:02.00]b\n", "the newer document wins");
        assert_eq!(source, "s2");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_by_name_blocks_the_document_it_served() {
        let dir = temp_dir("forget");
        let mut cache = DiskCache::open(&dir, 10);
        let key = key("稻香");
        cache.put(&key, "kugou", "周杰伦 - 稻香", "[00:01.00]x\n");

        let removed = cache.remove_matching("稻香");
        assert_eq!(removed.len(), 1);
        assert!(cache.is_empty(), "the entry is gone");
        assert!(!path_for(&dir, hash(&key)).exists(), "its file is gone");
        assert!(
            cache.is_blocked(&key, "kugou", "周杰伦 - 稻香", "[00:01.00]x\n"),
            "and the document is refused next time"
        );
        let rejected = cache.rejected();
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].0, "稻香", "the identity survives the entry");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_by_the_other_name_order_works() {
        let dir = temp_dir("swapped");
        let mut cache = DiskCache::open(&dir, 10);
        let song = TrackKey {
            title: "一步成诗".into(),
            artist: "王诗安".into(),
            album: String::new(),
            duration_ms: Some(243_000),
        };
        cache.put(&song, "qq music qrc", "王诗安 - 一步成诗", "x");
        // Written artist-first, which is how a user is likely to type it.
        let removed = cache.remove_matching("王诗安 - 一步成诗");
        assert_eq!(removed.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrected_revision_is_not_refused() {
        let dir = temp_dir("revised");
        let mut cache = DiskCache::open(&dir, 10);
        let key = key("revised");

        let wrong = "[00:01.00]wrong words\n";
        cache.block(&key, "kugou", "artist - revised", wrong);
        assert!(cache.is_blocked(&key, "kugou", "artist - revised", wrong));
        assert!(
            !cache.is_blocked(&key, "kugou", "artist - revised", "[00:01.00]right words\n"),
            "a revision with different bytes is allowed through"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn allowing_a_track_clears_its_refusals() {
        let dir = temp_dir("allow");
        let mut cache = DiskCache::open(&dir, 10);
        let key = key("allowed");
        cache.block(&key, "kugou", "artist - allowed", "x");
        cache.block(&key, "qq", "artist - allowed", "y");
        assert_eq!(cache.rejected().len(), 2);

        let allowed = cache.allow_matching("allowed");
        assert_eq!(allowed.len(), 2);
        assert!(cache.rejected().is_empty());
        assert!(!cache.is_blocked(&key, "kugou", "artist - allowed", "x"));
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn forgetting_something_absent_changes_nothing() {
        let dir = temp_dir("absent");
        let mut cache = DiskCache::open(&dir, 10);
        cache.put(&key("a"), "s", "d", "x");
        assert!(cache.remove_matching("nothing like this").is_empty());
        assert_eq!(cache.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn the_plugin_cache_is_separate_from_the_standalone_one() {
        let Some(standalone) = default_dir() else {
            eprintln!("no writable app data directory, skipping");
            return;
        };
        let Some(obs) = obs_dir() else {
            eprintln!("no writable app data directory, skipping");
            return;
        };
        assert_ne!(standalone, obs, "the two programs keep their own cache");
        let tail: Vec<_> = obs
            .components()
            .rev()
            .take(3)
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert_eq!(tail, ["lyrics", "obs", "lyric-overlay"]);
        assert_eq!(standalone.file_name().unwrap(), "lyrics");
        assert!(obs.is_dir(), "the directory is created on demand");
    }
    #[test]
    fn a_zero_capacity_cache_stores_nothing() {
        let dir = temp_dir("zero");
        let mut cache = DiskCache::open(&dir, 0);
        cache.put(&key("a"), "s", "d", "x");
        assert!(cache.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
