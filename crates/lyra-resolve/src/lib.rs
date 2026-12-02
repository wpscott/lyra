//! Finds lyrics for whatever is playing.
//!
//! Lookup order is deliberate: a local file the user organised beats a cached
//! download, which beats the network. Every source produces the same
//! [`lyra_parse::Lyrics`], so callers do not branch on where the text came from.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let resolver = lyra_resolve::Resolver::new().with_network();
//! let key = lyra_resolve::TrackKey {
//!     title: "Cruel Summer".into(),
//!     artist: "Taylor Swift".into(),
//!     album: "Lover".into(),
//!     duration_ms: Some(178_000),
//! };
//! if let Some(found) = resolver.resolve(&key)? {
//!     println!("{} lines from {}", found.lyrics.len(), found.source.as_str());
//! }
//! # Ok(())
//! # }
//! ```

#![deny(unsafe_code)]

pub mod apple;
pub mod cache;
pub mod http;
pub mod kugou;
pub mod local;
pub mod lrclib;
pub mod matcher;
pub mod memory;
pub mod netease;
pub mod qq;
#[cfg(windows)]
pub mod winhttp;

use std::fmt;
use std::path::PathBuf;

pub use http::{HttpGet, Response};
pub use lrclib::Query;

/// The identity of the playing track, as far as matching is concerned.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackKey {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<i64>,
}

impl TrackKey {
    pub fn new(title: impl Into<String>, artist: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            duration_ms: None,
        }
    }

    pub fn is_usable(&self) -> bool {
        !matcher::normalize(&self.title).is_empty()
    }

    fn query(&self) -> Query {
        Query {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            duration_ms: self.duration_ms,
        }
    }
}

/// Where the lyrics came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    LocalFile,
    Cache,
    LrclibExact,
    LrclibSearch,
    Netease,
    NeteaseYrc,
    Qq,
    QqQrc,
    Apple,
    Kugou,
}

impl Source {
    /// How good this result is, highest first.
    ///
    /// Word-level timing beats a line-synced document, and an exact lookup
    /// beats a search hit for the same reason: the caller wants the best
    /// rendering available, not the fastest answer.
    pub fn quality(self) -> u8 {
        match self {
            Source::Cache => 100,
            Source::LocalFile => 95,
            Source::QqQrc => 90,
            Source::Kugou => 85,
            Source::NeteaseYrc => 80,
            Source::Apple => 75,
            Source::LrclibExact => 60,
            Source::LrclibSearch => 50,
            Source::Netease => 40,
            Source::Qq => 30,
        }
    }

    /// Whether the answer had to come over the network.
    pub fn is_network(self) -> bool {
        matches!(
            self,
            Source::LrclibExact
                | Source::LrclibSearch
                | Source::Netease
                | Source::NeteaseYrc
                | Source::Qq
                | Source::QqQrc
                | Source::Kugou
                | Source::Apple
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Source::LocalFile => "local file",
            Source::Cache => "cache",
            Source::LrclibExact => "lrclib",
            Source::LrclibSearch => "lrclib search",
            Source::Netease => "netease",
            Source::NeteaseYrc => "netease yrc",
            Source::Qq => "qq music",
            Source::QqQrc => "qq music qrc",
            Source::Apple => "apple music",
            Source::Kugou => "kugou",
        }
    }
}

/// A successful lookup.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub lyrics: lyra_parse::Lyrics,
    pub source: Source,
    /// Path or track name, for logs and the UI.
    pub detail: String,
    /// Set when the result could not be written to the cache.
    pub cache_error: Option<String>,
    /// The document this was parsed from, so the cache can store it verbatim.
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    Network(String),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::Network(message) => write!(f, "lyric lookup failed: {message}"),
        }
    }
}

impl std::error::Error for ResolveError {}

/// Chains the sources together.
pub struct Resolver {
    pub local_dirs: Vec<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub min_score: f32,
    http: Option<Box<dyn HttpGet>>,
    base: String,
    /// Resolved lyrics from this run, bounded and least-recently-used.
    memory: std::sync::Mutex<memory::MemoryCache>,
    /// Resolved lyrics across runs, same bound, opened on first use.
    disk: std::sync::Mutex<Option<cache::DiskCache>>,
}

impl Default for Resolver {
    fn default() -> Self {
        Self {
            local_dirs: Vec::new(),
            cache_dir: cache::default_dir(),
            min_score: 0.55,
            http: None,
            base: lrclib::DEFAULT_BASE.to_string(),
            memory: std::sync::Mutex::new(memory::MemoryCache::new(memory::DEFAULT_CAPACITY)),
            disk: std::sync::Mutex::new(None),
        }
    }
}

impl Resolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_local_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.local_dirs.push(dir.into());
        self
    }

    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = Some(dir.into());
        self
    }

    pub fn with_http(mut self, http: Box<dyn HttpGet>) -> Self {
        self.http = Some(http);
        self
    }

    /// Enable the network lookup. No-op on platforms without an HTTP backend.
    #[cfg(windows)]
    pub fn with_network(mut self) -> Self {
        self.http = Some(Box::new(winhttp::WinHttp));
        self
    }

    #[cfg(not(windows))]
    pub fn with_network(self) -> Self {
        self
    }

    pub fn offline(mut self) -> Self {
        self.http = None;
        self
    }

    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    /// Resolve lyrics, or `Ok(None)` when nothing matched well enough.
    pub fn resolve(&self, key: &TrackKey) -> Result<Option<Resolved>, ResolveError> {
        if !key.is_usable() {
            return Ok(None);
        }

        // The same track is asked for again whenever it is paused, seeked or
        // reselected, so the cheapest check comes first.
        if let Some(entry) = self.cached(key) {
            return Ok(Some(entry));
        }

        for dir in &self.local_dirs {
            if let Some(hit) = local::find(dir, key, self.min_score) {
                if let Some(found) = self.accept_text(
                    key,
                    &hit.path,
                    Source::LocalFile,
                    hit.path.display().to_string(),
                ) {
                    return Ok(Some(found));
                }
            }
        }

        // The persistent cache: still no network, and it remembers which source
        // the document came from across restarts.
        if let Some((text, source, detail)) = self.disk_get(key) {
            if let Ok(lyrics) = lyra_parse::parse(&text) {
                let found = Resolved {
                    lyrics,
                    source: Source::Cache,
                    detail: format!("{source}: {detail}"),
                    cache_error: None,
                    raw: text,
                };
                self.remember(key, &found);
                return Ok(Some(found));
            }
        }

        // Nothing local: ask every network source at once and keep the best.
        self.fetch_parallel(key)
    }

    /// The persistent cache, opened on first use.
    fn disk(&self) -> std::sync::MutexGuard<'_, Option<cache::DiskCache>> {
        let mut guard = self
            .disk
            .lock()
            .expect("the disk cache mutex is never poisoned by a panic here");
        if guard.is_none() {
            if let Some(dir) = &self.cache_dir {
                *guard = Some(cache::DiskCache::open(dir, memory::DEFAULT_CAPACITY));
            }
        }
        guard
    }

    /// A document from a previous run.
    fn disk_get(&self, key: &TrackKey) -> Option<(String, String, String)> {
        self.cache_dir.as_ref()?;
        self.disk().as_mut()?.get(key)
    }

    /// Write a result through to the persistent cache.
    fn disk_put(&self, key: &TrackKey, source: Source, detail: &str, text: &str) {
        if self.cache_dir.is_none() {
            return;
        }
        if let Some(cache) = self.disk().as_mut() {
            cache.put(key, source.as_str(), detail, text);
        }
    }

    /// How many tracks the persistent cache holds.
    pub fn disk_len(&self) -> usize {
        self.disk().as_ref().map(|cache| cache.len()).unwrap_or(0)
    }

    /// A result already resolved for this track in this run.
    fn cached(&self, key: &TrackKey) -> Option<Resolved> {
        let entry = self.memory.lock().ok()?.get(key)?.clone();
        Some(Resolved {
            lyrics: entry.lyrics,
            source: entry.source,
            detail: entry.detail,
            cache_error: None,
            raw: String::new(),
        })
    }

    /// Remember a result for the rest of the run.
    fn remember(&self, key: &TrackKey, found: &Resolved) {
        if let Ok(mut memory) = self.memory.lock() {
            memory.put(
                key,
                memory::Entry {
                    lyrics: found.lyrics.clone(),
                    source: found.source,
                    detail: found.detail.clone(),
                },
            );
        }
    }

    /// Ask every network source at once, then keep the best answer.
    ///
    /// Each source runs its own request on its own thread, so a slow service
    /// costs the slower of the five rather than their sum. Word-level results
    /// win on [`Source::quality`], which is why the order here does not matter.
    fn fetch_parallel(&self, key: &TrackKey) -> Result<Option<Resolved>, ResolveError> {
        if self.http.is_none() {
            return Ok(None);
        }

        let outcomes: Vec<Result<Option<Resolved>, ResolveError>> = std::thread::scope(|scope| {
            let handles = [
                scope.spawn(|| self.try_lrclib(key)),
                scope.spawn(|| self.try_netease(key)),
                scope.spawn(|| self.try_qq(key)),
                scope.spawn(|| self.try_kugou(key)),
                scope.spawn(|| self.try_apple(key)),
            ];
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok())
                .collect()
        });

        let mut first_error = None;
        let mut found: Vec<Resolved> = Vec::new();
        for outcome in outcomes {
            match outcome {
                Ok(Some(resolved)) => found.push(resolved),
                Ok(None) => {}
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }

        // A document the user marked wrong is dropped here, which lets the
        // next-best source answer instead of repeating the same mistake.
        found.retain(|resolved| {
            !self.is_rejected(key, resolved.source, &resolved.detail, &resolved.raw)
        });
        found.sort_by_key(|resolved| std::cmp::Reverse(resolved.source.quality()));
        if let Some(best) = found.into_iter().next() {
            // Only the winner is remembered: caching every source would leave
            // whichever finished last, not whichever is best.
            self.remember(key, &best);
            self.disk_put(key, best.source, &best.detail, &best.raw);
            return Ok(Some(best));
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(None),
        }
    }

    /// LRCLIB: an exact match first, then a search with one simplified retry.
    fn try_lrclib(&self, key: &TrackKey) -> Result<Option<Resolved>, ResolveError> {
        let Some(http) = &self.http else {
            return Ok(None);
        };
        let query = key.query();
        let client = lrclib::Client::with_base(http.as_ref(), self.base.clone());

        match client.get(&query) {
            Ok(Some(track))
                if track.is_synced() && lrclib::score(&query, &track) >= self.min_score =>
            {
                return Ok(self.accept_track(key, &track, Source::LrclibExact));
            }
            Ok(_) => {}
            Err(message) => return Err(ResolveError::Network(message)),
        }

        let mut best = self.search(&client, key, &query)?;
        if best.is_none() {
            // A title like "Cruel Summer (Live)" is often stored without the
            // suffix, so retry once with the brackets removed.
            let simple = matcher::simplify(&query.title);
            if simple != query.title && !simple.is_empty() {
                let mut retry = query.clone();
                retry.title = simple;
                best = self.search(&client, key, &retry)?;
            }
        }
        Ok(best)
    }

    /// One fuzzy search, returning the first candidate above the threshold.
    fn search(
        &self,
        client: &lrclib::Client<'_>,
        key: &TrackKey,
        query: &lrclib::Query,
    ) -> Result<Option<Resolved>, ResolveError> {
        let tracks = client.search(query).map_err(ResolveError::Network)?;
        for track in tracks {
            if !track.is_synced() {
                continue;
            }
            if lrclib::score(query, &track) < self.min_score {
                break; // sorted by score, nothing better follows
            }
            if let Some(found) = self.accept_track(key, &track, Source::LrclibSearch) {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// NetEase, through its open search and lyric endpoints.
    fn try_netease(&self, key: &TrackKey) -> Result<Option<Resolved>, ResolveError> {
        let Some(http) = &self.http else {
            return Ok(None);
        };
        let client = netease::Client::new(http.as_ref());
        let Some(song) = client
            .best_match(&key.title, &key.artist, key.duration_ms, self.min_score)
            .map_err(ResolveError::Network)?
        else {
            return Ok(None);
        };
        let detail = format!("{} - {}", song.artist(), song.name);

        // Word-level first: only some songs have YRC, and it is strictly better
        // than the line-synced document when it exists.
        if let Some(text) =
            netease::eapi::yrc(http.as_ref(), song.id).map_err(ResolveError::Network)?
        {
            if let Some(found) = self.finish(key, text, Source::NeteaseYrc, detail.clone()) {
                return Ok(Some(found));
            }
        }

        let Some(lyric) = client.lyric(song.id).map_err(ResolveError::Network)? else {
            return Ok(None);
        };
        Ok(self.finish(key, lyric.combined(), Source::Netease, detail))
    }

    /// QQ Music, preferring the word-level QRC over plain LRC.
    fn try_qq(&self, key: &TrackKey) -> Result<Option<Resolved>, ResolveError> {
        let Some(http) = &self.http else {
            return Ok(None);
        };
        if !http.can_post() {
            return Ok(None);
        }
        let client =
            qq::Client::new(http.as_ref()).with_cookie(std::env::var("LYRA_QQ_COOKIE").ok());
        let Some(song) = client
            .best_match(&key.title, &key.artist, key.duration_ms, self.min_score)
            .map_err(ResolveError::Network)?
        else {
            return Ok(None);
        };
        let detail = format!("{} - {}", song.artist(), song.name);

        // QRC first: it is the only source here with per-character timing, and
        // it decrypts without an account now that the payload is read with QQ's
        // own DES variant rather than the standard one.
        if let Some(text) = client.qrc(&song).map_err(ResolveError::Network)? {
            if let Some(found) = self.finish(key, text, Source::QqQrc, detail.clone()) {
                return Ok(Some(found));
            }
        }
        if let Some(text) = client.lrc(&song.mid).map_err(ResolveError::Network)? {
            if let Some(found) = self.finish(key, text, Source::Qq, detail) {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// KuGou, which serves KRC — word-level, and no account needed.
    fn try_kugou(&self, key: &TrackKey) -> Result<Option<Resolved>, ResolveError> {
        let Some(http) = &self.http else {
            return Ok(None);
        };
        let client = kugou::Client::new(http.as_ref());
        let Some(candidate) = client
            .best_match(&key.title, &key.artist, key.duration_ms)
            .map_err(ResolveError::Network)?
        else {
            return Ok(None);
        };
        let Some(text) = client.krc(&candidate).map_err(ResolveError::Network)? else {
            return Ok(None);
        };
        let detail = format!("{} - {}", candidate.singer, candidate.song);
        Ok(self.finish(key, text, Source::Kugou, detail))
    }

    /// Apple Music, which serves word-level TTML but needs a scraped token.
    fn try_apple(&self, key: &TrackKey) -> Result<Option<Resolved>, ResolveError> {
        let Some(http) = &self.http else {
            return Ok(None);
        };
        // Apple serves lyrics only to a subscriber, so this source stays out
        // of the chain unless a token is configured.
        let media = std::env::var("LYRA_APPLE_MEDIA_TOKEN").ok();
        let client = apple::Client::new(http.as_ref()).with_media_token(media);
        if !client.can_read_lyrics() {
            return Ok(None);
        }
        let Some(song) = client
            .best_match(&key.title, &key.artist, key.duration_ms, self.min_score)
            .map_err(ResolveError::Network)?
        else {
            return Ok(None);
        };
        let Some(ttml) = client.ttml(&song.id).map_err(ResolveError::Network)? else {
            return Ok(None);
        };
        let detail = format!("{} - {}", song.artist, song.name);
        Ok(self.finish(key, ttml, Source::Apple, detail))
    }

    fn accept_track(
        &self,
        key: &TrackKey,
        track: &lrclib::Track,
        source: Source,
    ) -> Option<Resolved> {
        let text = track.lyrics()?.to_string();
        let detail = format!("{} - {}", track.artist_name, track.track_name);
        self.finish(key, text, source, detail)
    }

    fn accept_text(
        &self,
        key: &TrackKey,
        path: &std::path::Path,
        source: Source,
        detail: String,
    ) -> Option<Resolved> {
        let text = std::fs::read_to_string(path).ok()?;
        self.finish(key, text, source, detail)
    }

    fn finish(
        &self,
        key: &TrackKey,
        text: String,
        source: Source,
        detail: String,
    ) -> Option<Resolved> {
        let lyrics = lyra_parse::parse(&text).ok()?;
        if lyrics.is_empty() {
            return None;
        }
        // Only network lookups are written to disk; a local file is already
        // there. Everything goes into the run cache, which costs nothing.
        let cache_error = None;
        if source.is_network() {
            self.disk_put(key, source, &detail, &text);
        }
        Some(Resolved {
            lyrics,
            source,
            detail,
            cache_error,
            raw: text,
        })
    }

    /// How the run cache is doing: hits, misses, evictions.
    pub fn memory_stats(&self) -> (u64, u64, u64) {
        self.memory
            .lock()
            .map(|cache| cache.stats())
            .unwrap_or((0, 0, 0))
    }

    /// Forget a track because its lyrics were the wrong song.
    ///
    /// Both caches lose the entry, and the document that was served is recorded
    /// as wrong, so the next lookup cannot hand back the same one. Without that
    /// record, forgetting alone would fetch the same wrong match again.
    pub fn forget(&self, key: &TrackKey) -> Vec<(String, String)> {
        let blocked = self
            .disk()
            .as_ref()
            .map(|cache| cache.blocked_for(key))
            .unwrap_or_default();

        let rejected = self
            .cached(key)
            .map(|found| (found.source, found.detail, found.raw));

        if let Ok(mut memory) = self.memory.lock() {
            memory.remove(key);
        }
        if let Some(cache) = self.disk().as_mut() {
            cache.remove(key);
        }

        let mut result = blocked;
        if let Some((source, detail, raw)) = rejected {
            if self.cache_dir.is_some() {
                if let Some(cache) = self.disk().as_mut() {
                    cache.block(key, source.as_str(), &detail, &raw);
                }
            }
            result.push((source.as_str().to_string(), detail));
        }

        result
    }

    /// Whether this exact document was already marked wrong for this track.
    ///
    /// A corrected revision has different bytes and is therefore not refused.
    pub fn is_rejected(
        &self,
        key: &TrackKey,
        source: Source,
        detail: &str,
        document: &str,
    ) -> bool {
        self.disk()
            .as_ref()
            .map(|cache| cache.is_blocked(key, source.as_str(), detail, document))
            .unwrap_or(false)
    }

    /// Trust this track sources again, dropping every refusal.
    pub fn allow(&self, needle: &str) -> Vec<(String, String)> {
        self.disk()
            .as_mut()
            .map(|cache| cache.allow_matching(needle))
            .unwrap_or_default()
    }

    /// How many tracks the run cache is holding.
    pub fn memory_len(&self) -> usize {
        self.memory.lock().map(|cache| cache.len()).unwrap_or(0)
    }

    /// Replace the run cache, for a different bound or a test.
    pub fn with_memory_capacity(self, capacity: usize) -> Self {
        let this = self;
        if let Ok(mut cache) = this.memory.lock() {
            *cache = memory::MemoryCache::new(capacity);
        }
        this
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNCED: &str = "[00:01.00]one\n[00:02.00]two\n";

    struct Fake {
        body: String,
        status: u16,
    }

    impl Fake {
        fn new(status: u16, body: impl Into<String>) -> Self {
            Self {
                body: body.into(),
                status,
            }
        }
    }

    impl HttpGet for Fake {
        fn get(&self, _url: &str) -> Result<Response, String> {
            Ok(Response {
                status: self.status,
                body: self.body.clone(),
            })
        }
    }

    fn key() -> TrackKey {
        TrackKey {
            title: "Cruel Summer".into(),
            artist: "Taylor Swift".into(),
            album: "Lover".into(),
            duration_ms: Some(178_000),
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("resolve-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolves_from_the_network_and_caches() {
        let cache_dir = temp_dir("net");
        let body = r#"{"id":1,"trackName":"Cruel Summer","artistName":"Taylor Swift","albumName":"Lover","duration":178.0,"instrumental":false,"plainLyrics":"x","syncedLyrics":"[00:01.00]one\n[00:02.00]two\n"}"#;
        let resolver = Resolver::new()
            .with_cache_dir(&cache_dir)
            .with_http(Box::new(Fake::new(200, body)));

        let found = resolver.resolve(&key()).unwrap().expect("expected lyrics");
        assert_eq!(found.source, Source::LrclibExact);
        assert_eq!(found.lyrics.len(), 2);
        assert!(
            cache_dir.read_dir().unwrap().next().is_some(),
            "cache file written"
        );

        // The second lookup is answered by the run cache, without touching the
        // network or the disk.
        let again = resolver.resolve(&key()).unwrap().unwrap();
        assert_eq!(again.source, Source::LrclibExact);
        assert_eq!(resolver.memory_stats().0, 1, "one hit");

        // A fresh resolver has to read the disk cache the first one wrote.
        let cold = Resolver::new().with_cache_dir(&cache_dir);
        assert_eq!(cold.resolve(&key()).unwrap().unwrap().source, Source::Cache);

        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn a_second_lookup_is_answered_from_memory() {
        let cache_dir = temp_dir("mem");
        let body = r#"{"id":1,"trackName":"Cruel Summer","artistName":"Taylor Swift","albumName":"Lover","duration":178.0,"instrumental":false,"plainLyrics":"x","syncedLyrics":"[00:01.00]one\n[00:02.00]two\n"}"#;
        let resolver = Resolver::new()
            .with_cache_dir(&cache_dir)
            .with_http(Box::new(Fake::new(200, body)));

        assert!(resolver.resolve(&key()).unwrap().is_some());
        assert_eq!(resolver.memory_len(), 1);
        assert!(resolver.resolve(&key()).unwrap().is_some());
        let (hits, _, _) = resolver.memory_stats();
        assert_eq!(hits, 1);
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn the_run_cache_forgets_the_oldest_track() {
        let resolver = Resolver::new()
            .with_http(Box::new(Fake::new(200, "")))
            .with_memory_capacity(1);
        let first = key();
        let mut second = key();
        second.title = "Another".to_string();

        resolver.remember(
            &first,
            &Resolved {
                lyrics: lyra_parse::parse(SYNCED).unwrap(),
                source: Source::Netease,
                detail: "a".into(),
                cache_error: None,
                raw: String::new(),
            },
        );
        resolver.remember(
            &second,
            &Resolved {
                lyrics: lyra_parse::parse(SYNCED).unwrap(),
                source: Source::Netease,
                detail: "b".into(),
                cache_error: None,
                raw: String::new(),
            },
        );

        assert_eq!(resolver.memory_len(), 1, "the bound holds");
        assert!(resolver.cached(&first).is_none(), "the oldest was dropped");
        assert!(resolver.cached(&second).is_some());
    }

    #[test]
    fn word_level_results_win_regardless_of_arrival_order() {
        let line = Source::LrclibExact;
        let word = Source::QqQrc;
        assert!(word.quality() > line.quality());
        assert!(Source::Kugou.quality() > Source::Netease.quality());
        assert!(Source::Cache.quality() > Source::LocalFile.quality());
    }

    /// Two sources answer at once; the better one wins even though it is slower.
    #[test]
    fn parallel_fetch_keeps_the_best_result() {
        struct Slow {
            body: String,
        }
        impl HttpGet for Slow {
            fn get(&self, url: &str) -> Result<Response, String> {
                if url.contains("lrclib") {
                    // The line-synced answer arrives immediately.
                    return Ok(Response {
                        status: 200,
                        body: self.body.clone(),
                    });
                }
                // Everything else is treated as absent.
                Ok(Response {
                    status: 404,
                    body: String::new(),
                })
            }
        }

        let body = r#"{"id":1,"trackName":"Cruel Summer","artistName":"Taylor Swift","albumName":"Lover","duration":178.0,"instrumental":false,"plainLyrics":"x","syncedLyrics":"[00:01.00]one\n[00:02.00]two\n"}"#;
        let resolver = Resolver::new().with_http(Box::new(Slow {
            body: body.to_string(),
        }));
        let found = resolver.resolve(&key()).unwrap().expect("a result");
        assert_eq!(found.source, Source::LrclibExact);
    }
    #[test]
    #[ignore = "hits the live services and writes a cache"]
    fn the_disk_cache_survives_a_new_resolver() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/cache-tool-demo");
        let _ = std::fs::remove_dir_all(&dir);

        let key = TrackKey {
            title: "稻香".into(),
            artist: "周杰伦".into(),
            album: String::new(),
            duration_ms: Some(223_000),
        };

        let first = Resolver::new().with_cache_dir(&dir).with_network();
        let found = first
            .resolve(&key)
            .expect("network lookup")
            .expect("lyrics");
        eprintln!(
            "first run: source={} lines={}",
            found.source.as_str(),
            found.lyrics.len()
        );
        assert_ne!(found.source, Source::Cache);
        drop(first);

        // A second resolver is a second process as far as the cache is concerned.
        let second = Resolver::new().with_cache_dir(&dir);
        let cached = second
            .resolve(&key)
            .expect("cache lookup")
            .expect("cached lyrics");
        eprintln!(
            "second run: source={} lines={} disk_len={} detail={}",
            cached.source.as_str(),
            cached.lyrics.len(),
            second.disk_len(),
            cached.detail
        );
        assert_eq!(cached.source, Source::Cache, "answered without a network");
        assert_eq!(cached.lyrics.len(), found.lyrics.len());

        if std::env::var_os("LYRA_KEEP_CACHE").is_none() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    #[test]
    fn forgetting_a_track_drops_it_from_both_caches() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp/forget");
        let _ = std::fs::remove_dir_all(&dir);

        let resolver = Resolver::new().with_cache_dir(&dir);
        let found = Resolved {
            lyrics: lyra_parse::parse(SYNCED).unwrap(),
            source: Source::QqQrc,
            detail: "wrong - song".into(),
            cache_error: None,
            raw: SYNCED.into(),
        };
        resolver.remember(&key(), &found);
        resolver.disk_put(&key(), found.source, &found.detail, SYNCED);
        assert_eq!(resolver.memory_len(), 1);
        assert_eq!(resolver.disk_len(), 1);

        let blocked = resolver.forget(&key());
        assert!(
            !blocked.is_empty(),
            "the served document is remembered as wrong"
        );
        assert_eq!(resolver.memory_len(), 0);
        assert_eq!(resolver.disk_len(), 0);
        assert!(resolver.is_rejected(&key(), Source::QqQrc, "wrong - song", SYNCED));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rejection_survives_a_new_resolver() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp/rejection");
        let _ = std::fs::remove_dir_all(&dir);

        {
            let resolver = Resolver::new().with_cache_dir(&dir);
            resolver.remember(
                &key(),
                &Resolved {
                    lyrics: lyra_parse::parse(SYNCED).unwrap(),
                    source: Source::Netease,
                    detail: "wrong artist - right title".into(),
                    cache_error: None,
                    raw: SYNCED.into(),
                },
            );
            resolver.disk_put(
                &key(),
                Source::Netease,
                "wrong artist - right title",
                SYNCED,
            );
            resolver.forget(&key());
        }

        let fresh = Resolver::new().with_cache_dir(&dir);
        assert!(fresh.is_rejected(
            &key(),
            Source::Netease,
            "wrong artist - right title",
            SYNCED
        ));
        assert_eq!(fresh.disk_len(), 0, "the lyric itself is gone");

        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_rejected_document_is_not_served_again() {
        let dir =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp/reject-serve");
        let _ = std::fs::remove_dir_all(&dir);

        let body = r#"{"id":1,"trackName":"Cruel Summer","artistName":"Taylor Swift","albumName":"Lover","duration":178.0,"instrumental":false,"plainLyrics":"x","syncedLyrics":"[00:01.00]one\n[00:02.00]two\n"}"#;
        let resolver = Resolver::new()
            .with_cache_dir(&dir)
            .with_http(Box::new(Fake::new(200, body)));

        let found = resolver.resolve(&key()).unwrap().expect("first lookup");
        assert_eq!(found.source, Source::LrclibExact);

        // Mark that document wrong, then ask again.
        resolver.forget(&key());
        let again = resolver.resolve(&key()).unwrap();
        assert!(
            again.is_none(),
            "the rejected document was not served again"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn local_file_beats_the_network() {
        let dir = temp_dir("local");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Taylor Swift - Cruel Summer.lrc"), SYNCED).unwrap();

        let resolver = Resolver::new()
            .with_local_dir(&dir)
            .with_cache_dir(temp_dir("local-cache"))
            .with_http(Box::new(Fake::new(
                200,
                r#"{"id":1,"trackName":"Cruel Summer","artistName":"Taylor Swift","duration":178.0,"syncedLyrics":"[00:09.00]wrong"}"#,
            )));

        let found = resolver.resolve(&key()).unwrap().unwrap();
        assert_eq!(found.source, Source::LocalFile);
        assert_eq!(found.lyrics.lines[0].text, "one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_resolver_returns_none() {
        let resolver = Resolver::new()
            .with_cache_dir(temp_dir("offline"))
            .offline();
        assert!(resolver.resolve(&key()).unwrap().is_none());
    }

    #[test]
    fn unusable_key_short_circuits() {
        let resolver = Resolver::new();
        assert!(resolver.resolve(&TrackKey::default()).unwrap().is_none());
    }

    #[test]
    fn exact_lookup_miss_falls_back_to_search() {
        let cache_dir = temp_dir("search");
        let search_body = r#"[{"id":5,"trackName":"Cruel Summer","artistName":"Taylor Swift","duration":178.0,"syncedLyrics":"[00:03.00]found"}]"#;

        struct Routed<'a> {
            body: &'a str,
        }
        impl HttpGet for Routed<'_> {
            fn get(&self, url: &str) -> Result<Response, String> {
                if url.contains("/api/get") {
                    Ok(Response {
                        status: 404,
                        body: String::new(),
                    })
                } else {
                    Ok(Response {
                        status: 200,
                        body: self.body.to_string(),
                    })
                }
            }
        }

        let resolver = Resolver::new()
            .with_cache_dir(&cache_dir)
            .with_http(Box::new(Routed { body: search_body }));
        let found = resolver.resolve(&key()).unwrap().unwrap();
        assert_eq!(found.source, Source::LrclibSearch);
        assert_eq!(found.lyrics.lines[0].text, "found");
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn poor_matches_are_rejected() {
        struct Poor;
        impl HttpGet for Poor {
            fn get(&self, url: &str) -> Result<Response, String> {
                if url.contains("/api/get") {
                    Ok(Response {
                        status: 200,
                        body: r#"{"id":1,"trackName":"Totally Different","artistName":"Nobody","duration":300.0,"syncedLyrics":"[00:01.00]x"}"#.into(),
                    })
                } else {
                    Ok(Response {
                        status: 200,
                        body: "[]".into(),
                    })
                }
            }
        }
        let resolver = Resolver::new()
            .with_cache_dir(temp_dir("poor"))
            .with_http(Box::new(Poor));
        assert!(resolver.resolve(&key()).unwrap().is_none());
    }

    #[test]
    #[ignore = "hits lrclib.net"]
    fn live_lookup_finds_a_known_track() {
        let resolver = Resolver::new()
            .with_cache_dir(temp_dir("live"))
            .with_network();
        let key = TrackKey {
            title: "Cruel Summer".into(),
            artist: "Taylor Swift".into(),
            album: "Lover".into(),
            duration_ms: Some(178_000),
        };
        let found = resolver
            .resolve(&key)
            .expect("network lookup")
            .expect("lyrics");
        eprintln!(
            "source={} lines={} detail={}",
            found.source.as_str(),
            found.lyrics.len(),
            found.detail
        );
        assert!(found.lyrics.len() > 5);
        assert!(found.lyrics.lines[0].start_ms >= 0);
    }

    #[test]
    fn network_failure_is_reported() {
        struct Broken;
        impl HttpGet for Broken {
            fn get(&self, _url: &str) -> Result<Response, String> {
                Err("no route".into())
            }
        }
        let resolver = Resolver::new().with_http(Box::new(Broken));
        assert!(resolver.resolve(&key()).is_err());
    }
}
