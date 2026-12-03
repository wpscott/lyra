//! On-disk lyric cache.
//!
//! One file per track, named by a hash of the normalized identity. Files hold
//! the raw lyric text so a cached entry parses exactly like a downloaded one. A
//! translation that another service had is in a second file beside it.
//!
//! Several programs can have one folder open: the overlay, the cache tool, every
//! source in OBS. See `DiskCache::begin`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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
        let mut dir = PathBuf::from(base).join("lyra");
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

/// Where the translation is, when another service had it.
fn translation_path(dir: &Path, hash: u64) -> PathBuf {
    dir.join(format!("{hash:016x}.translation.lrc"))
}

pub fn read(dir: &Path, hash: u64) -> Option<String> {
    read_file(&path_for(dir, hash))
}

fn read_file(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .filter(|text| !text.trim().is_empty())
}

pub fn write(dir: &Path, hash: u64, text: &str) -> std::io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let path = path_for(dir, hash);
    write_file(&path, text)?;
    Ok(path)
}

/// Write through a temporary file, so a crash cannot leave a half file that would
/// parse as a truncated lyric.
fn write_file(path: &Path, text: &str) -> io::Result<()> {
    let temp = path.with_extension("tmp");
    fs::write(&temp, text)?;
    patiently(MOMENT, &IN_USE, || fs::rename(&temp, path))
}

/// How long a virus scanner or a backup may have a file open.
const MOMENT: Duration = Duration::from_millis(500);

/// What Windows answers meanwhile.
const IN_USE: [i32; 2] = [5, SHARING_VIOLATION];
const SHARING_VIOLATION: i32 = 32;

/// How long to wait for the other programs with the folder open. A change takes
/// milliseconds, but there can be a crowd: every source in OBS looks up the same
/// track at the same moment.
const PATIENCE: Duration = Duration::from_secs(5);

/// Try again while the error is one of `busy`.
fn patiently<T>(
    patience: Duration,
    busy: &[i32],
    mut attempt: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let end = Instant::now() + patience;
    loop {
        match attempt() {
            Err(error)
                if error
                    .raw_os_error()
                    .map_or(false, |code| busy.contains(&code))
                    && Instant::now() < end =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            done => return done,
        }
    }
}

/// Keep other programs from changing the folder for as long as the file is open.
/// Windows closes it when the program ends, however it ends.
#[cfg(windows)]
fn lock(dir: &Path, patience: Duration) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    options.share_mode(0);
    patiently(patience, &[SHARING_VIOLATION], || {
        options.open(dir.join("index.lock"))
    })
}

#[cfg(not(windows))]
fn lock(_dir: &Path, _patience: Duration) -> io::Result<fs::File> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Delete everything stored for one track.
fn delete(dir: &Path, hash: u64) {
    let _ = fs::remove_file(path_for(dir, hash));
    let _ = fs::remove_file(translation_path(dir, hash));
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
    /// There is a change that is not on disk.
    dirty: bool,
    /// How long to wait for the lock: not at all, once somebody has kept it for
    /// longer than any change takes.
    patience: Duration,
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

impl Block {
    fn new(key: &TrackKey, origin: &Origin) -> Self {
        Self {
            hash: hash(key).to_string(),
            title: key.title.clone(),
            artist: key.artist.clone(),
            source: origin.source.clone(),
            detail: origin.detail.clone(),
            digest: origin.digest.clone(),
        }
    }
}

/// Which document was served, named closely enough to refuse that one and
/// nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origin {
    /// The service. Never "cache", which only passes documents on: a refusal
    /// against it would match nothing that ever answers a lookup.
    pub source: String,
    /// The service's own name for the track.
    pub detail: String,
    /// Digest of the document, empty when the document is not known.
    pub digest: String,
}

impl Origin {
    pub fn new(source: &str, detail: &str, document: &str) -> Self {
        Self {
            source: source.to_string(),
            detail: detail.to_string(),
            digest: if document.is_empty() {
                String::new()
            } else {
                digest(document)
            },
        }
    }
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
        let mut cache = DiskCache {
            dir: dir.into(),
            capacity,
            index: Index::default(),
            dirty: false,
            patience: PATIENCE,
        };
        let _lock = cache.begin();
        cache.prune_missing();
        cache.enforce_capacity();
        cache.flush();
        cache
    }

    /// Take the lock and catch up with the other programs, as every change does
    /// first. The lock lasts as long as the value returned.
    ///
    /// Without this each program would write back the index it read when it
    /// started, and everything the others stored or refused since would be gone.
    ///
    /// There is no lock in a folder that cannot be written to, nor when somebody
    /// hangs. The lookup goes on all the same, and waits for that one only once.
    #[must_use]
    fn begin(&mut self) -> Option<fs::File> {
        let lock = lock(&self.dir, self.patience);
        let error = lock.as_ref().err().and_then(io::Error::raw_os_error);
        self.patience = match error {
            Some(SHARING_VIOLATION) => Duration::ZERO,
            _ => PATIENCE,
        };
        let lock = lock.ok();
        // What could not be written is only here.
        if self.dirty {
            return lock;
        }
        let index = self.dir.join("index.json");
        match patiently(MOMENT, &IN_USE, || fs::read_to_string(&index)) {
            Ok(text) => {
                let index = serde_json::from_str::<Index>(&text).ok();
                if let Some(index) = index.filter(|index| index.version == 1) {
                    self.index = index;
                }
            }
            // Somebody emptied the folder.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.index = Index::default();
            }
            Err(_) => {}
        }
        lock
    }

    /// Catch up with the other programs, before asking what is refused.
    pub fn refresh(&mut self) {
        let _lock = self.begin();
        self.flush();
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
        let _lock = self.begin();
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

    /// The translation stored beside the document for this track.
    pub fn translation(&self, key: &TrackKey) -> Option<String> {
        read_file(&translation_path(&self.dir, hash_of(key)))
    }

    /// Store a document, evicting the least recently used track if needed.
    pub fn put(&mut self, key: &TrackKey, source: &str, detail: &str, text: &str) {
        self.put_translated(key, source, detail, text, None);
    }

    /// [`DiskCache::put`], with an LRC document another service translated.
    pub fn put_translated(
        &mut self,
        key: &TrackKey,
        source: &str,
        detail: &str,
        text: &str,
        translation: Option<&str>,
    ) {
        if self.capacity == 0 {
            return;
        }
        // The lock needs a folder to be in.
        let _ = fs::create_dir_all(&self.dir);
        let _lock = self.begin();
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
        // One from before belongs to a document that is gone.
        let path = translation_path(&self.dir, hash_of(key));
        let _ = match translation {
            Some(translation) => write_file(&path, translation),
            None => fs::remove_file(&path),
        };
        self.dirty = true;
        self.enforce_capacity();
        self.flush();
    }

    /// Write the index if anything changed. What fails is tried again with the next
    /// change, and holds for this run until then.
    fn flush(&mut self) {
        if !self.dirty || fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        if let Ok(text) = serde_json::to_string(&self.index) {
            self.dirty = write_file(&self.dir.join("index.json"), &text).is_err();
        }
    }

    /// Drop entries whose file vanished, which a user may have deleted.
    fn prune_missing(&mut self) {
        let dir = self.dir.clone();
        let before = self.index.entries.len();
        self.index.entries.retain(|meta| {
            let Ok(hash) = meta.hash.parse::<u64>() else {
                return false;
            };
            let exists = path_for(&dir, hash).exists();
            if !exists {
                delete(&dir, hash);
            }
            exists
        });
        self.dirty |= self.index.entries.len() != before;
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
                delete(&self.dir, hash);
            }
            self.dirty = true;
        }
    }
}

impl DiskCache {
    /// Forget one track: its entry and its file.
    ///
    /// Refusals stay. They are why the next lookup moves on to another source,
    /// and only [`DiskCache::allow_matching`] takes them back.
    pub fn remove(&mut self, key: &TrackKey) -> bool {
        let _lock = self.begin();
        let removed = self.drop_entry(key);
        self.flush();
        removed
    }

    fn drop_entry(&mut self, key: &TrackKey) -> bool {
        let hash = hash(key).to_string();
        let before = self.index.entries.len();
        self.index.entries.retain(|meta| meta.hash != hash);
        let removed = self.index.entries.len() != before;

        delete(&self.dir, hash_of(key));
        self.dirty |= removed;
        removed
    }

    /// Forget one track and refuse the document that was served for it, or what is
    /// stored when nobody knows. Returns every refusal for the track.
    pub fn forget(&mut self, key: &TrackKey, served: Option<Origin>) -> Vec<(String, String)> {
        let _lock = self.begin();
        let served = served.or_else(|| self.origin(key));
        self.drop_entry(key);
        if let Some(origin) = served {
            self.add_block(Block::new(key, &origin));
        }
        self.flush();
        self.blocked_for(key)
    }

    /// What the disk would serve for this track, without counting as a use.
    pub fn origin(&self, key: &TrackKey) -> Option<Origin> {
        let hash = hash(key).to_string();
        let meta = self.index.entries.iter().find(|meta| meta.hash == hash)?;
        let text = read(&self.dir, hash_of(key))?;
        Some(Origin::new(&meta.source, &meta.detail, &text))
    }

    /// Remember that a document was the wrong match for this track.
    ///
    /// The digest is what makes the refusal narrow: if the source later fixes
    /// the lyric the document changes, so the block stops applying on its own.
    pub fn block(&mut self, key: &TrackKey, source: &str, detail: &str, document: &str) {
        self.refuse(key, &Origin::new(source, detail, document));
    }

    /// [`DiskCache::block`] for a refusal recorded without the document text.
    pub fn refuse(&mut self, key: &TrackKey, origin: &Origin) {
        let _lock = self.begin();
        self.add_block(Block::new(key, origin));
        self.flush();
    }

    fn add_block(&mut self, block: Block) {
        if !self.index.blocked.contains(&block) {
            self.index.blocked.push(block);
            self.dirty = true;
        }
    }

    /// Whether this exact document was marked wrong for this track.
    ///
    /// A document with different bytes is not refused: that is a revision, and
    /// revisions are exactly what a refusal should not outlive.
    pub fn is_blocked(&self, key: &TrackKey, source: &str, detail: &str, document: &str) -> bool {
        self.is_refused(key, &Origin::new(source, detail, document))
    }

    /// [`DiskCache::is_blocked`] for a refusal recorded without the document text.
    pub fn is_refused(&self, key: &TrackKey, origin: &Origin) -> bool {
        let hash = hash(key).to_string();
        self.index.blocked.iter().any(|block| {
            block.hash == hash
                && block.source == origin.source
                && block.detail == origin.detail
                && (block.digest.is_empty()
                    || origin.digest.is_empty()
                    || block.digest == origin.digest)
        })
    }

    /// Clear every refusal for this track, so its sources are trusted again.
    pub fn allow_matching(&mut self, needle: &str) -> Vec<(String, String)> {
        let needle = needle.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let _lock = self.begin();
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
        self.dirty |= self.index.blocked.len() != before;
        self.flush();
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
        let _lock = self.begin();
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
            let mut document = String::new();
            if let Ok(hash) = meta.hash.parse::<u64>() {
                document = read(&self.dir, hash).unwrap_or_default();
                delete(&self.dir, hash);
            }
            // The document that was about to be served is the one to avoid, so
            // forgetting without this would fetch exactly the same match again.
            if !meta.source.is_empty() {
                let origin = Origin::new(&meta.source, &meta.detail, &document);
                self.add_block(Block {
                    hash: meta.hash.clone(),
                    title: meta.title.clone(),
                    artist: meta.artist.clone(),
                    source: origin.source,
                    detail: origin.detail,
                    digest: origin.digest,
                });
            }
            removed.push((meta.title, meta.artist));
            self.dirty = true;
        }
        self.flush();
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
            let text = "[00:01.00]x\n";
            cache.put_translated(&key("gone"), "s", "d", text, Some(text));
        }
        fs::remove_file(path_for(&dir, hash(&key("gone")))).unwrap();
        let cache = DiskCache::open(&dir, 10);
        assert!(cache.is_empty());
        assert_eq!(cache.translation(&key("gone")), None, "and so is the rest");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_translation_lives_and_goes_with_its_document() {
        let dir = temp_dir("translation");
        let files = || fs::read_dir(&dir).unwrap().count();
        let translated = "[00:01.00]a\n[00:01.00]b\n";
        let mut cache = DiskCache::open(&dir, 1);
        let store = |cache: &mut DiskCache, title: &str| {
            cache.put_translated(&key(title), "s", "d", "[00:01.00]a\n", Some(translated));
        };
        let empty = {
            store(&mut cache, "a");
            cache.remove(&key("a"));
            files()
        };

        store(&mut cache, "a");
        assert_eq!(
            DiskCache::open(&dir, 1).translation(&key("a")).as_deref(),
            Some(translated)
        );
        assert_eq!(files(), empty + 2);

        // Another document, without a translation of its own.
        cache.put(&key("a"), "s", "d", "[00:01.00]other\n");
        assert_eq!(cache.translation(&key("a")), None);
        assert_eq!(files(), empty + 1);

        // Removed by hand, by name, and to make room.
        store(&mut cache, "a");
        cache.remove(&key("a"));
        assert_eq!(files(), empty);
        store(&mut cache, "a");
        cache.remove_matching("a");
        assert_eq!(files(), empty);
        store(&mut cache, "a");
        store(&mut cache, "b");
        assert_eq!(cache.translation(&key("a")), None);
        assert_eq!(files(), empty + 2);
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
    fn forgetting_by_name_lets_a_revision_through() {
        let dir = temp_dir("forget-revision");
        let mut cache = DiskCache::open(&dir, 10);
        let key = key("稻香");
        cache.put(&key, "kugou", "周杰伦 - 稻香", "[00:01.00]wrong\n");
        cache.remove_matching("稻香");
        assert!(cache.is_blocked(&key, "kugou", "周杰伦 - 稻香", "[00:01.00]wrong\n"));
        assert!(!cache.is_blocked(&key, "kugou", "周杰伦 - 稻香", "[00:01.00]right\n"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_a_track_keeps_its_refusals() {
        let dir = temp_dir("keep-refusals");
        let mut cache = DiskCache::open(&dir, 10);
        let key = key("kept");
        cache.block(&key, "kugou", "artist - kept", "x");
        cache.put(&key, "qq music", "artist - kept", "[00:01.00]y\n");

        assert!(cache.remove(&key));
        assert!(cache.is_blocked(&key, "kugou", "artist - kept", "x"));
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
    fn two_programs_keep_what_the_other_one_did() {
        let dir = temp_dir("shared");
        let mut overlay = DiskCache::open(&dir, 10);
        let mut tool = DiskCache::open(&dir, 10);

        tool.block(&key("refused"), "kugou", "d", "x");
        overlay.put(&key("a"), "s", "d", "[00:01.00]a\n");
        tool.put(&key("b"), "s", "d", "[00:01.00]b\n");
        assert!(overlay.get(&key("b")).is_some(), "stored by the other one");

        tool.remove(&key("a"));
        assert!(overlay.get(&key("a")).is_none(), "removed by the other one");
        overlay.put(&key("c"), "s", "d", "[00:01.00]c\n");

        let cache = DiskCache::open(&dir, 10);
        assert!(cache.is_blocked(&key("refused"), "kugou", "d", "x"));
        let titles: Vec<_> = cache.entries().into_iter().map(|entry| entry.0).collect();
        assert_eq!(titles, ["b", "c"]);

        // Trusting a track again must not be undone either.
        assert_eq!(tool.allow_matching("refused").len(), 1);
        overlay.put(&key("d"), "s", "d", "[00:01.00]d\n");
        assert!(DiskCache::open(&dir, 10).rejected().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_change_undoes_what_another_program_did_meanwhile() {
        type Change = fn(&mut DiskCache);
        let changes: [(&str, Change); 8] = [
            ("get", |cache| drop(cache.get(&key("old")))),
            ("put", |cache| cache.put(&key("b"), "s", "d", "x")),
            ("remove", |cache| assert!(cache.remove(&key("old")))),
            ("forget", |cache| drop(cache.forget(&key("old"), None))),
            ("block", |cache| cache.block(&key("old"), "s", "d", "x")),
            ("allow", |cache| drop(cache.allow_matching("old"))),
            ("remove_matching", |cache| {
                drop(cache.remove_matching("old"))
            }),
            ("refresh", |cache| cache.refresh()),
        ];
        for (name, change) in changes {
            let dir = temp_dir("behind");
            let mut cache = DiskCache::open(&dir, 10);
            cache.put(&key("old"), "s", "d", "x");
            cache.block(&key("old refusal"), "s", "d", "x");

            let mut other = DiskCache::open(&dir, 10);
            other.put(&key("new"), "s", "d", "x");
            other.block(&key("new"), "s", "another", "y");
            change(&mut cache);

            let cache = DiskCache::open(&dir, 10);
            let titles: Vec<_> = cache.entries().into_iter().map(|entry| entry.0).collect();
            assert!(titles.contains(&"new".to_string()), "{name}: {titles:?}");
            assert!(cache.is_blocked(&key("new"), "s", "another", "y"), "{name}");
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn programs_writing_at_once_lose_nothing() {
        let dir = temp_dir("at-once");
        std::thread::scope(|scope| {
            for program in 0..4 {
                let dir = &dir;
                scope.spawn(move || {
                    let mut cache = DiskCache::open(dir, 1000);
                    for song in 0..5 {
                        let key = key(&format!("{program} {song}"));
                        cache.put(&key, "s", "d", "[00:01.00]x\n");
                        cache.block(&key, "kugou", "d", "x");
                    }
                });
            }
        });
        let cache = DiskCache::open(&dir, 1000);
        assert_eq!((cache.len(), cache.rejected().len()), (20, 20));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn a_change_waits_for_the_program_that_is_making_one() {
        let dir = temp_dir("lock");
        let index = dir.join("index.json");
        let held = lock(&dir, PATIENCE).expect("nobody else is here");
        std::thread::scope(|scope| {
            let other = scope.spawn(|| {
                DiskCache::open(&dir, 10).block(&key("a"), "s", "d", "x");
            });
            std::thread::sleep(Duration::from_millis(100));
            assert!(!index.exists(), "it did not wait");
            drop(held);
            other.join().unwrap();
        });
        assert!(index.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn a_program_that_hangs_is_waited_for_once() {
        let dir = temp_dir("hang");
        let mut cache = DiskCache::open(&dir, 10);
        let held = lock(&dir, PATIENCE).expect("nobody else is here");
        let begun = Instant::now();
        cache.patience = Duration::from_millis(200);
        cache.block(&key("a"), "s", "d", "x");
        assert!(begun.elapsed() >= Duration::from_millis(200));
        for title in ["b", "c", "d"] {
            cache.block(&key(title), "s", "d", "x");
        }
        assert!(begun.elapsed() < PATIENCE, "{:?}", begun.elapsed());

        // Once that program is gone, the lock counts again.
        drop(held);
        cache.refresh();
        assert_eq!(cache.patience, PATIENCE);
        assert_eq!(DiskCache::open(&dir, 10).rejected().len(), 4);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn a_virus_scanner_at_the_index_costs_nothing() {
        use std::os::windows::fs::OpenOptionsExt;
        // The first lets nobody in, the second only those who want to read.
        for share_mode in [0, 1] {
            let dir = temp_dir("scanner");
            let mut cache = DiskCache::open(&dir, 10);
            cache.block(&key("a"), "s", "d", "x");
            DiskCache::open(&dir, 10).block(&key("b"), "s", "d", "x");

            let mut options = fs::OpenOptions::new();
            options.read(true).share_mode(share_mode);
            let scanner = options.open(dir.join("index.json")).unwrap();
            std::thread::scope(|scope| {
                scope.spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    drop(scanner);
                });
                cache.block(&key("c"), "s", "d", "x");
            });
            let refused = DiskCache::open(&dir, 10).rejected().len();
            assert_eq!(refused, 3, "share mode {share_mode}");
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    #[cfg(windows)]
    fn an_index_that_cannot_be_read_does_not_count_as_empty() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = temp_dir("unreadable-index");
        let mut cache = DiskCache::open(&dir, 10);
        cache.put(&key("a"), "s", "d", "x");
        let mut options = fs::OpenOptions::new();
        options.read(true).share_mode(0);
        let held = options.open(dir.join("index.json")).unwrap();
        cache.refresh();
        assert_eq!(cache.len(), 1);

        drop(held);
        cache.block(&key("b"), "s", "d", "x");
        assert_eq!(DiskCache::open(&dir, 10).len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_cannot_be_written_holds_for_this_run() {
        let dir = temp_dir("unwritable");
        // Nothing can be written to a file when there is a folder in its place.
        let in_the_way = dir.join("index.tmp");
        fs::create_dir(&in_the_way).unwrap();
        let mut cache = DiskCache::open(&dir, 10);
        cache.block(&key("a"), "s", "d", "x");
        assert!(!dir.join("index.json").exists());
        cache.refresh();
        assert!(cache.is_blocked(&key("a"), "s", "d", "x"));

        // The next look at the folder writes it, without another change.
        fs::remove_dir(&in_the_way).unwrap();
        cache.refresh();
        let cache = DiskCache::open(&dir, 10);
        assert!(cache.is_blocked(&key("a"), "s", "d", "x"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_running_program_sees_what_happened_to_the_index() {
        let dir = temp_dir("index");
        let mut cache = DiskCache::open(&dir, 10);
        cache.block(&key("a"), "s", "d", "x");

        // Damaged, or written by a version to come: what it knew is better.
        for text in ["{", r#"{"version":2,"clock":0,"entries":[]}"#] {
            fs::write(dir.join("index.json"), text).unwrap();
            cache.refresh();
            assert!(cache.is_blocked(&key("a"), "s", "d", "x"), "{text}");
        }

        // Somebody emptied the folder to start again.
        fs::remove_file(dir.join("index.json")).unwrap();
        cache.refresh();
        assert!(!cache.is_blocked(&key("a"), "s", "d", "x"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn looking_into_a_folder_does_not_create_it() {
        let dir = temp_dir("absent-folder").join("typo");
        let mut cache = DiskCache::open(&dir, 10);
        assert!(cache.get(&key("a")).is_none());
        assert!(cache.remove_matching("a").is_empty());
        assert!(!dir.exists());
        cache.put(&key("a"), "s", "d", "[00:01.00]a\n");
        #[cfg(windows)]
        assert!(dir.join("index.lock").exists(), "stored without the lock");
        cache.block(&key("a"), "s", "d", "x");
        cache.block(&key("a"), "s", "d", "x");
        let cache = DiskCache::open(&dir, 10);
        assert_eq!((cache.len(), cache.rejected().len()), (1, 1));
        let _ = fs::remove_dir_all(dir.parent().unwrap());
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
        assert_eq!(tail, ["lyrics", "obs", "lyra"]);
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
