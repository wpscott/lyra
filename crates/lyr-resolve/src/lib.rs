//! Finds lyrics for whatever is playing.
//!
//! Lookup order is deliberate: a local file the user organised beats a cached
//! download, which beats the network. Every source produces the same
//! [`lyr_parse::Lyrics`], so callers do not branch on where the text came from.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let resolver = lyr_resolve::Resolver::new().with_network();
//! let key = lyr_resolve::TrackKey {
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

pub mod cache;
pub mod netease;
pub mod apple;
pub mod kugou;
pub mod qq;
pub mod http;
pub mod local;
pub mod lrclib;
pub mod matcher;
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
        Self { title: title.into(), artist: artist.into(), album: String::new(), duration_ms: None }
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
    pub lyrics: lyr_parse::Lyrics,
    pub source: Source,
    /// Path or track name, for logs and the UI.
    pub detail: String,
    /// Set when the result could not be written to the cache.
    pub cache_error: Option<String>,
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
}

impl Default for Resolver {
    fn default() -> Self {
        Self {
            local_dirs: Vec::new(),
            cache_dir: cache::default_dir(),
            min_score: 0.55,
            http: None,
            base: lrclib::DEFAULT_BASE.to_string(),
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
        let query = key.query();

        for dir in &self.local_dirs {
            if let Some(hit) = local::find(dir, key, self.min_score) {
                if let Some(found) = self.accept_text(key, &hit.path, Source::LocalFile, hit.path.display().to_string()) {
                    return Ok(Some(found));
                }
            }
        }

        if let Some(dir) = &self.cache_dir {
            if let Some(text) = cache::read(dir, cache::hash(key)) {
                if let Ok(lyrics) = lyr_parse::parse(&text) {
                    let detail = cache::path_for(dir, cache::hash(key)).display().to_string();
                    return Ok(Some(Resolved { lyrics, source: Source::Cache, detail, cache_error: None }));
                }
            }
        }

        let Some(http) = &self.http else { return Ok(None) };
        let client = lrclib::Client::with_base(http.as_ref(), self.base.clone());

        match client.get(&query) {
            Ok(Some(track)) if track.is_synced() && lrclib::score(&query, &track) >= self.min_score => {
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
        if let Some(found) = best {
            return Ok(Some(found));
        }

        if let Some(found) = self.try_netease(key)? {
            return Ok(Some(found));
        }

        if let Some(found) = self.try_qq(key)? {
            return Ok(Some(found));
        }

        if let Some(found) = self.try_kugou(key)? {
            return Ok(Some(found));
        }

        if let Some(found) = self.try_apple(key)? {
            return Ok(Some(found));
        }
        Ok(None)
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
        let Some(http) = &self.http else { return Ok(None) };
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
        if let Some(text) = netease::eapi::yrc(http.as_ref(), song.id).map_err(ResolveError::Network)? {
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
        let Some(http) = &self.http else { return Ok(None) };
        if !http.can_post() {
            return Ok(None);
        }
        let client = qq::Client::new(http.as_ref())
            .with_cookie(std::env::var("LYR_QQ_COOKIE").ok());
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
        let Some(http) = &self.http else { return Ok(None) };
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
        let Some(http) = &self.http else { return Ok(None) };
        // Apple serves lyrics only to a subscriber, so this source stays out
        // of the chain unless a token is configured.
        let media = std::env::var("LYR_APPLE_MEDIA_TOKEN").ok();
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

    fn accept_track(&self, key: &TrackKey, track: &lrclib::Track, source: Source) -> Option<Resolved> {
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

    fn finish(&self, key: &TrackKey, text: String, source: Source, detail: String) -> Option<Resolved> {
        let lyrics = lyr_parse::parse(&text).ok()?;
        if lyrics.is_empty() {
            return None;
        }
        // Only network lookups are cached; a local file is already on disk.
        let mut cache_error = None;
        if matches!(source, Source::LrclibExact | Source::LrclibSearch) {
            if let Some(dir) = &self.cache_dir {
                if let Err(err) = cache::write(dir, cache::hash(key), &text) {
                    cache_error = Some(err.to_string());
                }
            }
        }
        Some(Resolved { lyrics, source, detail, cache_error })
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
            Self { body: body.into(), status }
        }
    }

    impl HttpGet for Fake {
        fn get(&self, _url: &str) -> Result<Response, String> {
            Ok(Response { status: self.status, body: self.body.clone() })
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
        assert!(cache_dir.read_dir().unwrap().next().is_some(), "cache file written");

        let again = resolver.resolve(&key()).unwrap().unwrap();
        assert_eq!(again.source, Source::Cache);

        let _ = std::fs::remove_dir_all(&cache_dir);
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
        let resolver = Resolver::new().with_cache_dir(temp_dir("offline")).offline();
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
                    Ok(Response { status: 404, body: String::new() })
                } else {
                    Ok(Response { status: 200, body: self.body.to_string() })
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
                    Ok(Response { status: 200, body: "[]".into() })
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
        let found = resolver.resolve(&key).expect("network lookup").expect("lyrics");
        eprintln!("source={} lines={} detail={}", found.source.as_str(), found.lyrics.len(), found.detail);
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
