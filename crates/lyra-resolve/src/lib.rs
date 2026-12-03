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
#[cfg(windows)]
mod nls;
pub mod qq;
pub mod text;
pub mod translation;
#[cfg(windows)]
pub mod winhttp;

use std::fmt;
use std::path::PathBuf;

use lyra_parse::Format;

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

    /// Whether the two are one song to the listener, who sees a title and an
    /// artist. Players publish the album or the length late, or correct them.
    pub fn same_song(&self, other: &TrackKey) -> bool {
        self.title == other.title && self.artist == other.artist
    }

    /// Whether a finished lookup for this track still answers what is playing.
    ///
    /// A lookup takes seconds and the listener may have skipped on since, so a
    /// host asks this before it shows a result. A player that publishes the
    /// length a moment after the title starts a second lookup for the same
    /// song: words found for the first are still the right words, but "nothing
    /// found" has to wait for the second, which knows more.
    pub fn still_answers(&self, playing: Option<&TrackKey>, found: bool) -> bool {
        let Some(playing) = playing else {
            return false;
        };
        self == playing || (found && self.same_song(playing))
    }

    /// Whether a candidate is this song rather than one that shares its title.
    fn agrees(&self, title: &str, artist: &str, duration_ms: Option<i64>) -> bool {
        matcher::agrees(
            &self.title,
            &self.artist,
            self.duration_ms,
            title,
            artist,
            duration_ms,
        )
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

    const ALL: [Source; 10] = [
        Source::LocalFile,
        Source::Cache,
        Source::LrclibExact,
        Source::LrclibSearch,
        Source::Netease,
        Source::NeteaseYrc,
        Source::Qq,
        Source::QqQrc,
        Source::Apple,
        Source::Kugou,
    ];

    /// The source behind a name written by [`Source::as_str`], for a document
    /// read back from disk.
    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.as_str() == name)
    }

    /// The format this source serves, or `None` when it can be any of them.
    ///
    /// Guessing from the text instead would let one odd line decide for the
    /// whole document.
    fn format(self) -> Option<Format> {
        match self {
            Source::QqQrc => Some(Format::Qrc),
            Source::Kugou => Some(Format::Krc),
            Source::NeteaseYrc => Some(Format::Yrc),
            Source::Apple => Some(Format::Ttml),
            Source::LrclibExact | Source::LrclibSearch | Source::Netease | Source::Qq => {
                Some(Format::Lrc)
            }
            Source::LocalFile | Source::Cache => None,
        }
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

/// One source's answer, and whether it is the song or only a namesake.
struct Answer {
    found: Resolved,
    /// Title and artist both agree with what is playing.
    agrees: bool,
    /// An LRC document with this source's translation, which is worth having even
    /// when another source has the better timing.
    translated: Option<String>,
}

impl Answer {
    fn new(found: Resolved, agrees: bool) -> Self {
        Self {
            found,
            agrees,
            translated: None,
        }
    }
}

/// What one route to a song has. A source can have several, and one that fails
/// says nothing about the next, so the error is only kept for [`outcome`].
fn tolerate<T>(answer: Result<Option<T>, String>, failed: &mut Option<String>) -> Option<T> {
    match answer {
        Ok(document) => document,
        Err(message) => {
            failed.get_or_insert(message);
            None
        }
    }
}

/// What a source says in the end. A route that failed only matters when no other
/// had anything.
fn outcome(answer: Option<Answer>, failed: Option<String>) -> Result<Option<Answer>, ResolveError> {
    match (answer, failed) {
        (None, Some(message)) => Err(ResolveError::Network(message)),
        (answer, _) => Ok(answer),
    }
}

/// Parse a document as the format its source serves, guessing only when the
/// source is unknown, serves several, or did not serve what it usually does.
fn parse_document(source: Option<Source>, text: &str) -> Option<lyra_parse::Lyrics> {
    source
        .and_then(Source::format)
        .and_then(|format| lyra_parse::parse_with(text, format).ok())
        .filter(|lyrics| !lyrics.is_empty())
        .or_else(|| lyra_parse::parse(text).ok())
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
            // A file can have the right name and nothing in it that can be read.
            let mut hits = local::find(dir, key, self.min_score).into_iter();
            let found = hits.find_map(|hit| {
                let detail = hit.path.display().to_string();
                finish(text::read(&hit.path)?, Source::LocalFile, detail)
            });
            if found.is_some() {
                return Ok(found);
            }
        }

        // The persistent cache: still no network, and it remembers which source
        // the document came from across restarts.
        if let Some((found, origin)) = self.disk_get(key) {
            self.remember_from(key, &found, origin);
            return Ok(Some(found));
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

    /// A lyric from a previous run, unless it has been refused since.
    fn disk_get(&self, key: &TrackKey) -> Option<(Resolved, cache::Origin)> {
        self.cache_dir.as_ref()?;
        let (text, source, detail, translated) = {
            let mut disk = self.disk();
            let cache = disk.as_mut()?;
            let (text, source, detail) = cache.get(key)?;
            if cache.is_blocked(key, &source, &detail, &text) {
                cache.remove(key);
                return None;
            }
            (text, source, detail, cache.translation(key))
        };
        let mut lyrics = parse_document(Source::from_name(&source), &text)?;
        if let Some(translated) = translated {
            translation::add(&mut lyrics, &translated);
        }
        let origin = cache::Origin::new(&source, &detail, &text);
        let found = Resolved {
            lyrics,
            source: Source::Cache,
            detail: format!("{source}: {detail}"),
            cache_error: None,
            raw: text,
        };
        Some((found, origin))
    }

    /// Write a result through to the persistent cache, with the translation that
    /// came from elsewhere.
    fn disk_put(
        &self,
        key: &TrackKey,
        source: Source,
        detail: &str,
        text: &str,
        translated: Option<&str>,
    ) {
        if self.cache_dir.is_none() {
            return;
        }
        if let Some(cache) = self.disk().as_mut() {
            cache.put_translated(key, source.as_str(), detail, text, translated);
        }
    }

    /// How many tracks the persistent cache holds.
    pub fn disk_len(&self) -> usize {
        self.disk().as_ref().map(|cache| cache.len()).unwrap_or(0)
    }

    /// A result already resolved for this track in this run, unless another program
    /// has refused it since.
    fn cached(&self, key: &TrackKey) -> Option<Resolved> {
        let entry = self.memory.lock().ok()?.get(key)?.clone();
        let refused = self.disk().as_mut().map_or(false, |cache| {
            cache.refresh();
            cache.is_refused(key, &entry.origin)
        });
        if refused {
            return None;
        }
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
        let origin = cache::Origin::new(found.source.as_str(), &found.detail, &found.raw);
        self.remember_from(key, found, origin);
    }

    /// Remember a result that reached us through the cache, so that forgetting
    /// it refuses the service that served it rather than the cache.
    fn remember_from(&self, key: &TrackKey, found: &Resolved, origin: cache::Origin) {
        if let Ok(mut memory) = self.memory.lock() {
            memory.put(
                key,
                memory::Entry {
                    lyrics: found.lyrics.clone(),
                    source: found.source,
                    detail: found.detail.clone(),
                    origin,
                },
            );
        }
    }

    /// Ask every network source at once, then keep the best answer.
    ///
    /// Each source runs its own request on its own thread, so a slow service
    /// costs the slower of the five rather than their sum. The right song comes
    /// first and [`Source::quality`] second, so the order here does not matter.
    fn fetch_parallel(&self, key: &TrackKey) -> Result<Option<Resolved>, ResolveError> {
        if self.http.is_none() {
            return Ok(None);
        }

        let outcomes: Vec<Result<Option<Answer>, ResolveError>> = std::thread::scope(|scope| {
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
        let mut answers: Vec<Answer> = Vec::new();
        for outcome in outcomes {
            match outcome {
                Ok(Some(answer)) => answers.push(answer),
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
        if let Some(cache) = self.disk().as_mut() {
            cache.refresh();
            answers.retain(|Answer { found, .. }| {
                !cache.is_blocked(key, found.source.as_str(), &found.detail, &found.raw)
            });
        }
        // Better timing cannot make up for the wrong words, so a namesake only
        // wins when no source has the song itself.
        answers.sort_by_key(|Answer { found, agrees, .. }| {
            std::cmp::Reverse((*agrees, found.source.quality()))
        });
        let mut answers = answers.into_iter();
        let Some(Answer {
            found: mut best,
            translated,
            ..
        }) = answers.next()
        else {
            return first_error.map_or(Ok(None), Err);
        };

        // The service with the best timing is hardly ever the one that translates,
        // so the translation may come from another answer about the same song. If one
        // of them agrees with the track, the best one does too.
        let translated = translated
            .or_else(|| {
                let mut same_song = answers.filter(|other| other.agrees);
                same_song.find_map(|other| other.translated)
            })
            .filter(|document| translation::add(&mut best.lyrics, document));

        // Only the winner is remembered: caching every source would leave
        // whichever finished last, not whichever is best, and would put a
        // refused document back on disk.
        self.remember(key, &best);
        self.disk_put(
            key,
            best.source,
            &best.detail,
            &best.raw,
            translated.as_deref(),
        );
        Ok(Some(best))
    }

    /// LRCLIB: an exact match first, then a search with one simplified retry.
    fn try_lrclib(&self, key: &TrackKey) -> Result<Option<Answer>, ResolveError> {
        let Some(http) = &self.http else {
            return Ok(None);
        };
        let query = key.query();
        let client = lrclib::Client::with_base(http.as_ref(), self.base.clone());

        let mut failed = None;
        match client.get(&query) {
            Ok(Some(track))
                if track.is_synced() && lrclib::score(&query, &track) >= self.min_score =>
            {
                if let Some(answer) = accept_track(key, &track, Source::LrclibExact) {
                    return Ok(Some(answer));
                }
            }
            Ok(_) => {}
            Err(lrclib::Failure::Refused(message)) => failed = Some(message),
            Err(lrclib::Failure::Unreachable(message)) => {
                return Err(ResolveError::Network(message))
            }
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
        outcome(best, failed)
    }

    /// One fuzzy search, returning the first candidate above the threshold.
    fn search(
        &self,
        client: &lrclib::Client<'_>,
        key: &TrackKey,
        query: &lrclib::Query,
    ) -> Result<Option<Answer>, ResolveError> {
        let tracks = client.search(query).map_err(ResolveError::Network)?;
        for track in tracks {
            if !track.is_synced() {
                continue;
            }
            if lrclib::score(query, &track) < self.min_score {
                break; // sorted by score, nothing better follows
            }
            if let Some(found) = accept_track(key, &track, Source::LrclibSearch) {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// NetEase, through its open search and lyric endpoints.
    fn try_netease(&self, key: &TrackKey) -> Result<Option<Answer>, ResolveError> {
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
        let agrees = key.agrees(&song.name, &song.artist(), song.duration_ms);

        // Word-level first: only some songs have YRC, and it is strictly better
        // than the line-synced document when it exists.
        let mut failed = None;
        let words = if http.can_post() {
            tolerate(netease::eapi::yrc(http.as_ref(), song.id), &mut failed)
        } else {
            None
        };
        // The plain document is asked for either way: the translation is there.
        let plain = tolerate(client.lyric(song.id), &mut failed);
        let translated = plain
            .as_ref()
            .filter(|lyric| lyric.translation.is_some())
            .map(netease::Lyric::combined);
        let found = words
            .and_then(|text| finish(text, Source::NeteaseYrc, detail.clone()))
            .or_else(|| finish(plain?.combined(), Source::Netease, detail));
        let answer = found.map(|found| Answer {
            translated,
            ..Answer::new(found, agrees)
        });
        outcome(answer, failed)
    }

    /// QQ Music, preferring the word-level QRC over plain LRC.
    fn try_qq(&self, key: &TrackKey) -> Result<Option<Answer>, ResolveError> {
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
        let agrees = key.agrees(&song.name, &song.artist(), song.duration_ms);

        // QRC first: it is the only source here with per-character timing, and
        // it decrypts without an account now that the payload is read with QQ's
        // own DES variant rather than the standard one.
        let mut failed = None;
        let found = tolerate(client.qrc(&song), &mut failed)
            .and_then(|text| finish(text, Source::QqQrc, detail.clone()))
            .or_else(|| {
                let text = tolerate(client.lrc(&song.mid), &mut failed)?;
                finish(text, Source::Qq, detail)
            });
        outcome(found.map(|found| Answer::new(found, agrees)), failed)
    }

    /// KuGou, which serves KRC — word-level, and no account needed.
    fn try_kugou(&self, key: &TrackKey) -> Result<Option<Answer>, ResolveError> {
        let Some(http) = &self.http else {
            return Ok(None);
        };
        let client = kugou::Client::new(http.as_ref());
        let Some(candidate) = client
            .best_match(&key.title, &key.artist, key.duration_ms, self.min_score)
            .map_err(ResolveError::Network)?
        else {
            return Ok(None);
        };
        let Some(text) = client.krc(&candidate).map_err(ResolveError::Network)? else {
            return Ok(None);
        };
        let detail = format!("{} - {}", candidate.singer, candidate.song);
        let agrees = key.agrees(&candidate.song, &candidate.singer, candidate.duration_ms);
        Ok(finish(text, Source::Kugou, detail).map(|found| Answer::new(found, agrees)))
    }

    /// Apple Music, which serves word-level TTML but needs a scraped token.
    fn try_apple(&self, key: &TrackKey) -> Result<Option<Answer>, ResolveError> {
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
        let agrees = key.agrees(&song.name, &song.artist, song.duration_ms);
        Ok(finish(ttml, Source::Apple, detail).map(|found| Answer::new(found, agrees)))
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
    ///
    /// Earlier refusals stay, so forgetting twice moves on to a third source
    /// instead of back to the first. Returns every refusal for the track.
    pub fn forget(&self, key: &TrackKey) -> Vec<(String, String)> {
        let served = self.memory.lock().ok().and_then(|mut memory| {
            let origin = memory.get(key).map(|entry| entry.origin.clone());
            memory.remove(key);
            origin
        });

        let mut disk = self.disk();
        let Some(cache) = disk.as_mut() else {
            return served
                .map(|origin| (origin.source, origin.detail))
                .into_iter()
                .collect();
        };

        // With nothing looked up in this run, the next lookup would serve the disk's
        // copy, and that is the one refused.
        cache.forget(key, served)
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
        self.disk().as_mut().map_or(false, |cache| {
            cache.refresh();
            cache.is_blocked(key, source.as_str(), detail, document)
        })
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

fn accept_track(key: &TrackKey, track: &lrclib::Track, source: Source) -> Option<Answer> {
    let text = track.lyrics()?.to_string();
    let detail = format!("{} - {}", track.artist_name, track.track_name);
    let agrees = key.agrees(&track.track_name, &track.artist_name, track.duration_ms());
    finish(text, source, detail).map(|found| Answer::new(found, agrees))
}

/// Parse a document into a result. Nothing is stored here: only the answer that
/// wins the lookup is worth keeping.
fn finish(text: String, source: Source, detail: String) -> Option<Resolved> {
    let lyrics = parse_document(Some(source), &text)?;
    if lyrics.is_empty() {
        return None;
    }
    Some(Resolved {
        lyrics,
        source,
        detail,
        cache_error: None,
        raw: text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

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
            cache::path_for(&cache_dir, cache::hash(&key())).exists(),
            "cache file written"
        );

        // The second lookup is answered by the run cache, without touching the
        // network. The disk is only asked for refusals.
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
        let dir = temp_dir("oldest");
        let resolver = Resolver::new()
            .with_cache_dir(&dir)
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
        let _ = std::fs::remove_dir_all(&dir);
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
        // Every test names its own cache: the default one is the real cache of
        // whoever runs the suite, and this would leave "one, two" in it.
        let dir = temp_dir("parallel");
        let resolver = Resolver::new()
            .with_cache_dir(&dir)
            .with_http(Box::new(Slow {
                body: body.to_string(),
            }));
        let found = resolver.resolve(&key()).unwrap().expect("a result");
        assert_eq!(found.source, Source::LrclibExact);
        let _ = std::fs::remove_dir_all(&dir);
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
        let dir = temp_dir("forget");

        let resolver = Resolver::new().with_cache_dir(&dir);
        let found = Resolved {
            lyrics: lyra_parse::parse(SYNCED).unwrap(),
            source: Source::QqQrc,
            detail: "wrong - song".into(),
            cache_error: None,
            raw: SYNCED.into(),
        };
        resolver.remember(&key(), &found);
        resolver.disk_put(&key(), found.source, &found.detail, SYNCED, None);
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
        let dir = temp_dir("rejection");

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
                None,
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
        let dir = temp_dir("reject-serve");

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
        let cache_dir = temp_dir("local-cache");
        std::fs::write(dir.join("Taylor Swift - Cruel Summer.lrc"), SYNCED).unwrap();

        let resolver = Resolver::new()
            .with_local_dir(&dir)
            .with_cache_dir(&cache_dir)
            .with_http(Box::new(Fake::new(
                200,
                r#"{"id":1,"trackName":"Cruel Summer","artistName":"Taylor Swift","duration":178.0,"syncedLyrics":"[00:09.00]wrong"}"#,
            )));

        let found = resolver.resolve(&key()).unwrap().unwrap();
        assert_eq!(found.source, Source::LocalFile);
        assert_eq!(found.lyrics.lines[0].text, "one");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn offline_resolver_returns_none() {
        let dir = temp_dir("offline");
        let resolver = Resolver::new().with_cache_dir(&dir).offline();
        assert!(resolver.resolve(&key()).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unusable_key_short_circuits() {
        let dir = temp_dir("unusable");
        let resolver = Resolver::new().with_cache_dir(&dir);
        assert!(resolver.resolve(&TrackKey::default()).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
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
        let dir = temp_dir("poor");
        let resolver = Resolver::new()
            .with_cache_dir(&dir)
            .with_http(Box::new(Poor));
        assert!(resolver.resolve(&key()).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "hits lrclib.net"]
    fn live_lookup_finds_a_known_track() {
        let dir = temp_dir("live");
        let resolver = Resolver::new().with_cache_dir(&dir).with_network();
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
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn network_failure_is_reported() {
        struct Broken;
        impl HttpGet for Broken {
            fn get(&self, _url: &str) -> Result<Response, String> {
                Err("no route".into())
            }
        }
        let dir = temp_dir("broken");
        let resolver = Resolver::new()
            .with_cache_dir(&dir)
            .with_http(Box::new(Broken));
        assert!(resolver.resolve(&key()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    type Respond = dyn Fn(&str) -> Option<String> + Send + Sync;

    /// A network that answers by URL, and says "nothing" in each service's own
    /// words for the rest.
    struct Net(Box<Respond>);

    impl HttpGet for Net {
        fn get(&self, url: &str) -> Result<Response, String> {
            let (status, body) = match (self.0)(url) {
                Some(body) => (200, body),
                None if url.contains("/api/get") => (404, String::new()),
                None if url.contains("lrclib.net/api/search") => (200, "[]".into()),
                None if url.contains("/api/search/get") => (200, r#"{"code":200}"#.into()),
                None if url.contains("musicu.fcg") => (200, qq_nothing()),
                None => (200, "{}".into()),
            };
            Ok(Response { status, body })
        }

        fn can_post(&self) -> bool {
            true
        }

        fn post_form(&self, url: &str, _body: &str) -> Result<Response, String> {
            self.get(url)
        }
    }

    fn online(
        dir: &Path,
        answer: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Resolver {
        Resolver::new()
            .with_cache_dir(dir)
            .with_http(Box::new(Net(Box::new(answer))))
    }

    /// A network where the routes with this in their URL fail: with a status, or
    /// without an answer at all. It counts how often they were asked.
    struct Broken {
        net: Net,
        route: &'static str,
        status: Option<u16>,
        asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Broken {
        fn new(
            route: &'static str,
            status: Option<u16>,
            answer: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
        ) -> Self {
            Self {
                net: Net(Box::new(answer)),
                route,
                status,
                asked: Default::default(),
            }
        }
    }

    impl HttpGet for Broken {
        fn get(&self, url: &str) -> Result<Response, String> {
            if !url.contains(self.route) {
                return self.net.get(url);
            }
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let status = self.status.ok_or("no route")?;
            Ok(Response {
                status,
                body: "<html>".into(),
            })
        }

        fn can_post(&self) -> bool {
            true
        }

        fn post_form(&self, url: &str, _body: &str) -> Result<Response, String> {
            self.get(url)
        }
    }

    fn netease_song(title: &str, artist: &str, duration_ms: i64) -> String {
        format!(
            r#"{{"code":200,"result":{{"songs":[{{"id":1,"name":"{title}","artists":[{{"name":"{artist}"}}],"duration":{duration_ms}}}]}}}}"#
        )
    }

    fn lrclib_track(synced: &str) -> String {
        format!(
            r#"{{"id":1,"trackName":"Cruel Summer","artistName":"Taylor Swift","albumName":"Lover","duration":178.0,"syncedLyrics":"{synced}"}}"#
        )
    }

    fn qq_song(title: &str, artist: &str, seconds: i64) -> String {
        format!(
            r#"{{"music.search.SearchCgiService":{{"data":{{"body":{{"song":{{"list":[{{"mid":"m","id":9,"name":"{title}","interval":{seconds},"singer":[{{"name":"{artist}"}}]}}]}}}}}}}}}}"#
        )
    }

    fn qq_nothing() -> String {
        r#"{"music.search.SearchCgiService":{"code":0,"data":{"body":{"song":{"list":[]}}}}}"#
            .into()
    }

    /// QQ's lyric route, which serves an unencrypted document as base64.
    fn qq_lyric(document: &str) -> String {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut payload = String::new();
        for chunk in document.as_bytes().chunks(3) {
            let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
            let group = byte(0) << 16 | byte(1) << 8 | byte(2);
            for i in 0..4 {
                payload.push(if i <= chunk.len() {
                    DIGITS[(group >> (18 - 6 * i)) as usize & 63] as char
                } else {
                    '='
                });
            }
        }
        format!("<x><content>{payload}</content></x>")
    }

    fn served(resolver: &Resolver) -> Option<(Source, String)> {
        let found = resolver.resolve(&key()).expect("a lookup")?;
        Some((found.source, found.lyrics.lines[0].text.clone()))
    }

    #[test]
    fn a_namesake_with_better_timing_loses_to_the_song_itself() {
        let dir = temp_dir("namesake");
        let resolver = online(&dir, |url| {
            if url.contains("/api/get") {
                Some(lrclib_track("[00:01.00]the song"))
            } else if url.contains("musicu.fcg") {
                Some(qq_song("Cruel Summer", "Bananarama", 183))
            } else if url.contains("lyric_download") {
                Some(qq_lyric("[0,1000]Hot (0,500)summer(500,500)\n"))
            } else {
                None
            }
        });
        assert_eq!(
            served(&resolver),
            Some((Source::LrclibExact, "the song".into()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn word_level_wins_when_both_are_the_song() {
        let dir = temp_dir("both");
        let resolver = online(&dir, |url| {
            if url.contains("/api/get") {
                Some(lrclib_track("[00:01.00]line"))
            } else if url.contains("musicu.fcg") {
                Some(qq_song("Cruel Summer", "Taylor Swift", 178))
            } else if url.contains("lyric_download") {
                Some(qq_lyric("[0,1000]word (0,500)level(500,500)\n"))
            } else {
                None
            }
        });
        assert_eq!(
            served(&resolver),
            Some((Source::QqQrc, "word level".into()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bracketed_word_does_not_change_the_format() {
        // "](" also opens a YRC line. A line that begins with a bracketed word
        // stays QRC, so the text keeps "Hello".
        let dir = temp_dir("bracket");
        let document = "[0,1000]Hello (0,500)there(500,500)\n[2000,1000](Ooh)(2000,1000)\n";
        let answer = move |url: &str| {
            if url.contains("musicu.fcg") {
                Some(qq_song("Cruel Summer", "Taylor Swift", 178))
            } else if url.contains("lyric_download") {
                Some(qq_lyric(document))
            } else {
                None
            }
        };
        assert_eq!(
            served(&online(&dir, answer)),
            Some((Source::QqQrc, "Hello there".into()))
        );
        // The disk keeps the text, so a restart has to know the format too.
        assert_eq!(
            served(&online(&dir, |_| None)),
            Some((Source::Cache, "Hello there".into()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_after_a_restart_refuses_the_original_source() {
        let dir = temp_dir("forget-restart");
        let answer = |url: &str| {
            url.contains("/api/get")
                .then(|| lrclib_track("[00:01.00]wrong"))
        };
        assert!(served(&online(&dir, answer)).is_some());

        // The second run reads the lyric from disk, which is not a source.
        let second = online(&dir, answer);
        assert_eq!(served(&second), Some((Source::Cache, "wrong".into())));
        let refused = second.forget(&key());
        assert_eq!(
            refused,
            vec![("lrclib".into(), "Taylor Swift - Cruel Summer".into())]
        );
        assert_eq!(served(&second), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_before_any_lookup_refuses_what_the_disk_holds() {
        let dir = temp_dir("forget-cold");
        let answer = |url: &str| {
            url.contains("/api/get")
                .then(|| lrclib_track("[00:01.00]wrong"))
        };
        assert!(served(&online(&dir, answer)).is_some());

        let second = online(&dir, answer);
        assert_eq!(second.forget(&key()).len(), 1);
        assert_eq!(served(&second), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_twice_moves_on_instead_of_back() {
        let dir = temp_dir("forget-twice");
        let resolver = online(&dir, |url| {
            if url.contains("/api/get") {
                Some(lrclib_track("[00:01.00]second wrong"))
            } else if url.contains("musicu.fcg") {
                Some(qq_song("Cruel Summer", "Taylor Swift", 178))
            } else if url.contains("lyric_download") {
                Some(qq_lyric("[0,1000]first (0,500)wrong(500,500)\n"))
            } else if url.contains("/api/search/get") {
                Some(r#"{"code":200,"result":{"songs":[{"id":1,"name":"Cruel Summer","artists":[{"name":"Taylor Swift"}],"duration":178000}]}}"#.into())
            } else if url.contains("/api/song/lyric") {
                Some(r#"{"code":200,"lrc":{"lyric":"[00:01.00]right"}}"#.into())
            } else {
                None
            }
        });

        let mut shown = Vec::new();
        for _ in 0..3 {
            shown.push(served(&resolver).map(|(_, text)| text));
            resolver.forget(&key());
        }
        assert_eq!(
            shown,
            vec![
                Some("first wrong".into()),
                Some("second wrong".into()),
                Some("right".into())
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_document_does_not_come_back_from_disk() {
        let dir = temp_dir("refused");
        let resolver = online(&dir, |url| {
            url.contains("/api/get")
                .then(|| lrclib_track("[00:01.00]wrong"))
        });
        assert!(served(&resolver).is_some());
        resolver.forget(&key());

        // The first lookup asks the network again, and the second one finds
        // nothing on disk because only the winner is written there.
        assert_eq!(served(&resolver), None);
        assert_eq!(served(&resolver), None);
        assert_eq!(resolver.disk_len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_document_that_is_on_disk_all_the_same_is_not_served() {
        // Earlier versions put it back there.
        let dir = temp_dir("refused-on-disk");
        let mut cache = cache::DiskCache::open(&dir, 10);
        cache.put(&key(), "lrclib", "detail", "[00:01.00]wrong");
        cache.block(&key(), "lrclib", "detail", "[00:01.00]wrong");
        let resolver = Resolver::new().with_cache_dir(&dir);
        assert_eq!(served(&resolver), None);
        assert_eq!(resolver.disk_len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_refuses_what_was_shown_and_not_what_is_stored_by_now() {
        let dir = temp_dir("stored-since");
        let resolver = online(&dir, |url| {
            url.contains("/api/get")
                .then(|| lrclib_track("[00:01.00]shown"))
        });
        assert!(served(&resolver).is_some());
        // Another program has moved on to the next source.
        cache::DiskCache::open(&dir, 10).put(&key(), "kugou", "detail", "another");
        assert_eq!(
            resolver.forget(&key()),
            [("lrclib".into(), "Taylor Swift - Cruel Summer".into())]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrected_revision_is_served_again() {
        let dir = temp_dir("revision");
        let wrong = online(&dir, |url| {
            url.contains("/api/get")
                .then(|| lrclib_track("[00:01.00]wrong"))
        });
        assert!(served(&wrong).is_some());
        wrong.forget(&key());
        assert_eq!(served(&wrong), None);

        // The same source, under the same name, with the text put right.
        let fixed = online(&dir, |url| {
            url.contains("/api/get")
                .then(|| lrclib_track("[00:01.00]corrected"))
        });
        assert_eq!(
            served(&fixed),
            Some((Source::LrclibExact, "corrected".into()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_error_in_the_exact_lookup_leaves_the_search() {
        let search = |url: &str| {
            url.contains("lrclib.net/api/search")
                .then(|| format!("[{}]", lrclib_track("[00:01.00]found")))
        };
        // The second one is a page that is no track.
        for status in [500, 200] {
            let dir = temp_dir("get-error");
            let resolver = Resolver::new()
                .with_cache_dir(&dir)
                .with_http(Box::new(Broken::new("/api/get", Some(status), search)));
            assert_eq!(
                served(&resolver),
                Some((Source::LrclibSearch, "found".into()))
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn an_error_is_reported_when_the_search_has_nothing() {
        let dir = temp_dir("get-error-only");
        let resolver = Resolver::new()
            .with_cache_dir(&dir)
            .with_http(Box::new(Broken::new("/api/get", Some(500), |_| None)));
        assert!(resolver.resolve(&key()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_song_that_nobody_has_is_soon_given_up() {
        let dir = temp_dir("nobody");
        let begun = std::time::Instant::now();
        assert_eq!(served(&online(&dir, |_| None)), None);
        assert!(begun.elapsed().as_millis() < 1_500, "somebody was waiting");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_service_that_does_not_answer_is_asked_once() {
        // Every further question would wait for the same timeout again.
        let dir = temp_dir("unreachable");
        let network = Broken::new("lrclib.net", None, |_| None);
        let asked = network.asked.clone();
        let resolver = Resolver::new()
            .with_cache_dir(&dir)
            .with_http(Box::new(network));
        let mut key = key();
        key.title = "Cruel Summer (Live)".into();
        assert!(resolver.resolve(&key).is_err());
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_error_on_the_word_level_route_leaves_the_plain_lyric() {
        // NetEase and QQ each have a route for the word-level document and
        // another for the plain one. Neither depends on the other.
        let netease = |url: &str| {
            if url.contains("/api/search/get") {
                Some(netease_song("Cruel Summer", "Taylor Swift", 178_000))
            } else if url.contains("/api/song/lyric") {
                Some(r#"{"code":200,"lrc":{"lyric":"[00:01.00]plain"}}"#.into())
            } else {
                None
            }
        };
        let qq = |url: &str| {
            if url.contains("musicu.fcg") {
                Some(qq_song("Cruel Summer", "Taylor Swift", 178))
            } else if url.contains("fcg_query_lyric_new") {
                let lyric = "WzAwOjAxLjAwXXBsYWlu"; // [00:01.00]plain
                Some(format!(r#"cb({{"lyric":"{lyric}"}})"#))
            } else {
                None
            }
        };
        for status in [Some(500), None] {
            for (tag, network, source) in [
                (
                    "netease-error",
                    Broken::new("/eapi/", status, netease),
                    Source::Netease,
                ),
                (
                    "qq-error",
                    Broken::new("lyric_download", status, qq),
                    Source::Qq,
                ),
            ] {
                let dir = temp_dir(tag);
                let resolver = Resolver::new()
                    .with_cache_dir(&dir)
                    .with_http(Box::new(network));
                assert_eq!(served(&resolver), Some((source, "plain".into())));
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }

    #[test]
    fn an_error_on_the_plain_route_leaves_the_word_level_lyric() {
        // NetEase is asked for both, because the plain one has the translation.
        let netease =
            |url: &str| translated_by_netease("")(url).filter(|_| url.contains("music.163.com"));
        for status in [Some(500), None] {
            let dir = temp_dir("netease-plain-error");
            let resolver = Resolver::new()
                .with_cache_dir(&dir)
                .with_http(Box::new(Broken::new("/api/song/lyric", status, netease)));
            assert_eq!(
                served(&resolver),
                Some((Source::NeteaseYrc, "word level".into()))
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn word_timing_that_cannot_be_read_leaves_the_plain_lyric() {
        let dir = temp_dir("netease-unreadable");
        let resolver = online(&dir, |url| {
            if url.contains("/eapi/") {
                return Some(r#"{"yrc":{"lyric":"nothing of the kind"}}"#.into());
            }
            translated_by_netease("")(url).filter(|_| url.contains("music.163.com"))
        });
        assert_eq!(
            served(&resolver),
            Some((Source::Netease, "Word level".into()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_error_is_reported_when_no_route_has_the_lyric() {
        let found = |url: &str| {
            if url.contains("/api/search/get") {
                Some(netease_song("Cruel Summer", "Taylor Swift", 178_000))
            } else if url.contains("musicu.fcg") {
                Some(qq_song("Cruel Summer", "Taylor Swift", 178))
            } else {
                None
            }
        };
        // Either service has two routes for its lyrics. First both fail, then one
        // has nothing and the other fails.
        for (tag, routes) in [
            ("netease-routes", "/song/lyric"),
            ("qq-routes", "//c.y.qq.com"),
            ("netease-plain", "/api/song/lyric"),
            ("qq-plain", "fcg_query_lyric_new"),
        ] {
            let dir = temp_dir(tag);
            let resolver = Resolver::new()
                .with_cache_dir(&dir)
                .with_http(Box::new(Broken::new(routes, Some(500), found)));
            assert!(resolver.resolve(&key()).is_err(), "{tag}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_transport_without_post_still_reads_netease() {
        struct GetOnly(Net);
        impl HttpGet for GetOnly {
            fn get(&self, url: &str) -> Result<Response, String> {
                self.0.get(url)
            }
        }
        for lyric in ["[00:01.00]plain", ""] {
            let dir = temp_dir("get-only");
            let net = Net(Box::new(move |url| {
                if url.contains("/api/search/get") {
                    Some(netease_song("Cruel Summer", "Taylor Swift", 178_000))
                } else if url.contains("/api/song/lyric") {
                    Some(format!(r#"{{"code":200,"lrc":{{"lyric":"{lyric}"}}}}"#))
                } else {
                    None
                }
            }));
            let resolver = Resolver::new()
                .with_cache_dir(&dir)
                .with_http(Box::new(GetOnly(net)));
            // A song without a lyric is no error: nobody asked for its word timing.
            let expected = (!lyric.is_empty()).then(|| (Source::Netease, "plain".into()));
            assert_eq!(served(&resolver), expected);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Every service has the song, and only NetEase has it translated.
    fn translated_by_netease(qrc: &'static str) -> impl Fn(&str) -> Option<String> + Send + Sync {
        move |url: &str| {
            if url.contains("musicu.fcg") {
                Some(qq_song("Cruel Summer", "Taylor Swift", 178))
            } else if url.contains("lyric_download") {
                (!qrc.is_empty()).then(|| qq_lyric(qrc))
            } else if url.contains("/api/search/get") {
                Some(netease_song("Cruel Summer", "Taylor Swift", 178_200))
            } else if url.contains("/eapi/") {
                Some(r#"{"yrc":{"lyric":"[1000,900](1000,400,0)word (1400,500,0)level\n"}}"#.into())
            } else if url.contains("/api/song/lyric") {
                Some(
                    r#"{"code":200,"lrc":{"lyric":"[00:00.80]Word level\n[00:05.00]Next line\n"},
                        "tlyric":{"lyric":"[00:00.80]逐字\n[00:05.00]下一句\n"}}"#
                        .into(),
                )
            } else {
                None
            }
        }
    }

    fn translations(resolver: &Resolver) -> (Source, Vec<Option<String>>) {
        let found = resolver.resolve(&key()).expect("a lookup").expect("lyrics");
        let lines = found.lyrics.lines.into_iter();
        (found.source, lines.map(|line| line.translation).collect())
    }

    #[test]
    fn a_translation_survives_a_source_with_better_timing() {
        let dir = temp_dir("translated");
        let qrc =
            "[1200,900]word (1200,400)level(1600,500)\n[5200,900]next (5200,400)line(5600,500)\n";
        let expected = vec![Some("逐字".to_string()), Some("下一句".to_string())];
        assert_eq!(
            translations(&online(&dir, translated_by_netease(qrc))),
            (Source::QqQrc, expected.clone())
        );
        // It has to come back from disk too, with no network at all.
        let offline = Resolver::new().with_cache_dir(&dir);
        assert_eq!(translations(&offline), (Source::Cache, expected));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn netease_word_timing_keeps_netease_s_translation() {
        let dir = temp_dir("translated-yrc");
        let resolver = online(&dir, translated_by_netease(""));
        for _ in 0..2 {
            // The second time from the run cache.
            assert_eq!(
                translations(&resolver),
                (Source::NeteaseYrc, vec![Some("逐字".to_string())])
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_namesake_lends_no_translation() {
        // NetEase only has somebody else's song of that name, and it happens to
        // share a line.
        let dir = temp_dir("translated-namesake");
        let resolver = online(&dir, |url| {
            if url.contains("/api/get") {
                Some(lrclib_track("[00:00.80]Word level"))
            } else if url.contains("/api/search/get") {
                Some(netease_song("Cruel Summer", "Bananarama", 178_000))
            } else {
                translated_by_netease("")(url).filter(|_| url.contains("/api/song/lyric"))
            }
        });
        assert_eq!(translations(&resolver), (Source::LrclibExact, vec![None]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_translation_from_elsewhere_needs_its_own_file() {
        let stored = |dir: &Path| cache::DiskCache::open(dir, 10).translation(&key());

        let dir = temp_dir("translated-itself");
        let resolver = online(&dir, |url| {
            translated_by_netease("")(url).filter(|_| !url.contains("/eapi/"))
        });
        assert_eq!(translations(&resolver).0, Source::Netease);
        assert_eq!(stored(&dir), None, "the document has its translation");
        let _ = std::fs::remove_dir_all(&dir);

        let dir = temp_dir("translated-beside");
        let resolver = online(&dir, translated_by_netease(""));
        assert_eq!(translations(&resolver).0, Source::NeteaseYrc);
        assert!(stored(&dir).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_local_file_by_someone_else_is_not_used() {
        let dir = temp_dir("someone-else");
        std::fs::write(dir.join("Adele - Cruel Summer.lrc"), SYNCED).unwrap();
        let cache = temp_dir("someone-else-cache");
        let resolver = online(&cache, |url| {
            url.contains("/api/get")
                .then(|| lrclib_track("[00:01.00]the song"))
        })
        .with_local_dir(&dir);
        assert_eq!(
            served(&resolver),
            Some((Source::LrclibExact, "the song".into()))
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn local_files_come_in_every_format_and_encoding() {
        let gbk = b"[00:01.00]\xb5\xda\xd2\xbb\xbe\xe4\r\n[00:02.00]\xb5\xda\xb6\xfe\xbe\xe4\r\n";
        let files: [(&str, Vec<u8>); 5] = [
            ("krc", "[0,900]<0,900,0>第一句\n".into()),
            ("qrc", "[0,900]第一句(0,900)\n".into()),
            ("yrc", "[0,900](0,900,0)第一句\n".into()),
            ("lrc", "\u{feff}[00:01.00]第一句\n".into()),
            ("lrc", gbk.to_vec()),
        ];
        for (extension, bytes) in files {
            let dir = temp_dir("formats");
            std::fs::write(
                dir.join(format!("Taylor Swift - Cruel Summer.{extension}")),
                &bytes,
            )
            .unwrap();
            let cache = temp_dir("formats-cache");
            let resolver = Resolver::new().with_cache_dir(&cache).with_local_dir(&dir);
            assert_eq!(
                served(&resolver),
                Some((Source::LocalFile, "第一句".into())),
                "{extension}: {bytes:x?}"
            );
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::remove_dir_all(&cache);
        }
    }

    #[test]
    fn a_local_file_that_cannot_be_read_leaves_the_others() {
        // The best name belongs to a file of QQ Music's player, which is encrypted
        // in a way only that player knows, or to a text without times.
        for unreadable in [&b"\x98\x25\xb0\xac\xe3\x02\x83\x68"[..], b"no times"] {
            let dir = temp_dir("unreadable");
            std::fs::write(dir.join("Taylor Swift - Cruel Summer.qrc"), unreadable).unwrap();
            let cache = temp_dir("unreadable-cache");
            let resolver = Resolver::new().with_cache_dir(&cache).with_local_dir(&dir);
            assert_eq!(served(&resolver), None);

            std::fs::write(dir.join("Cruel Summer.lrc"), SYNCED).unwrap();
            assert_eq!(served(&resolver), Some((Source::LocalFile, "one".into())));
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::remove_dir_all(&cache);
        }
    }

    #[test]
    fn a_lyric_refused_by_another_program_is_not_shown_again() {
        // Two sources in OBS, or the overlay and the cache tool.
        let dir = temp_dir("two-programs");
        let answer = |url: &str| {
            url.contains("/api/get")
                .then(|| lrclib_track("[00:01.00]wrong"))
        };
        let (first, second) = (online(&dir, answer), online(&dir, answer));
        assert!(served(&first).is_some());
        assert!(served(&second).is_some());

        let third = online(&dir, answer);
        let refused = || {
            let track = "Taylor Swift - Cruel Summer";
            third.is_rejected(&key(), Source::LrclibExact, track, "[00:01.00]wrong")
        };
        assert!(!refused());
        second.forget(&key());
        assert!(refused());
        assert_eq!(served(&first), None, "from this run");
        assert_eq!(served(&second), None, "and the refusal is still there");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refusal_made_during_the_lookup_counts() {
        let dir = temp_dir("meanwhile");
        let folder = dir.clone();
        let resolver = online(&dir, move |url| {
            url.contains("/api/get").then(|| {
                // Another program is told that this is wrong, while we are asking.
                let track = "Taylor Swift - Cruel Summer";
                let mut other = cache::DiskCache::open(&folder, 10);
                other.block(&key(), "lrclib", track, "[00:01.00]wrong");
                lrclib_track("[00:01.00]wrong")
            })
        });
        assert_eq!(served(&resolver), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_result_only_answers_the_song_it_was_for() {
        let playing = key();
        let mut other = key();
        other.title = "Another".into();
        assert!(key().still_answers(Some(&playing), true));
        assert!(key().still_answers(Some(&playing), false));
        assert!(!other.still_answers(Some(&playing), true));
        assert!(!other.still_answers(Some(&playing), false));
        assert!(!key().still_answers(None, true), "the session closed");

        // The player published the length after the title.
        let mut early = key();
        early.duration_ms = None;
        assert!(early.still_answers(Some(&playing), true));
        assert!(!early.still_answers(Some(&playing), false));
    }

    #[test]
    fn every_source_can_be_read_back_from_its_name() {
        for source in Source::ALL {
            assert_eq!(Source::from_name(source.as_str()), Some(source));
        }
        assert_eq!(Source::from_name("a source that was removed"), None);
    }
}
