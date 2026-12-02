//! Apple Music's lyric source, which serves word-level TTML.
//!
//! Apple's catalogue API wants a bearer token, and the token is not published:
//! it is scraped from the JavaScript bundle behind `music.apple.com`, the way
//! Lyricify-Lyrics-Helper (Apache-2.0) does it. Three steps:
//!
//! ```text
//! GET https://music.apple.com/us/browse          -> an assets/index*.js URL
//! GET that bundle                                -> an eyJ… JWT
//! GET amp-api.music.apple.com/v1/catalog/…        -> songs and their TTML
//! ```
//!
//! Everything downstream is [`lyra_parse::ttml`], which turns the document into
//! lines and syllables.

use std::cell::RefCell;

use serde::Deserialize;

use crate::http::{encode_component, HttpGet};
use crate::matcher;

const BROWSE: &str = "https://music.apple.com/us/browse";
const API: &str = "https://amp-api.music.apple.com/v1/catalog";

/// Apple checks the origin of catalogue requests.
const ORIGIN: &str = "https://music.apple.com";

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub id: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<i64>,
}

pub struct Client<'a> {
    http: &'a dyn HttpGet,
    token: RefCell<Option<String>>,
    media_token: Option<String>,
}

impl<'a> Client<'a> {
    pub fn new(http: &'a dyn HttpGet) -> Self {
        Self {
            http,
            token: RefCell::new(None),
            media_token: None,
        }
    }

    /// Use a subscriber token, which is what makes lyrics available at all.
    pub fn with_media_token(mut self, token: Option<String>) -> Self {
        self.media_token = token.filter(|t| !t.trim().is_empty());
        self
    }

    /// Whether this client can ask for lyrics.
    pub fn can_read_lyrics(&self) -> bool {
        self.media_token.is_some()
    }

    fn token(&self) -> Result<String, String> {
        if let Some(token) = self.token.borrow().as_ref() {
            return Ok(token.clone());
        }
        let html = self.http.get_with(BROWSE, &[("User-Agent", UA)])?;
        if html.status != 200 {
            return Err(format!("Apple's browse page answered {}", html.status));
        }
        let mut last = "no assets/index script in the browse page".to_string();
        for script in script_urls(&html.body) {
            let bundle = match self.http.get_with(&script, &[("User-Agent", UA)]) {
                Ok(bundle) if bundle.status == 200 => bundle,
                Ok(bundle) => {
                    last = format!("{script} answered {}", bundle.status);
                    continue;
                }
                Err(message) => {
                    last = message;
                    continue;
                }
            };
            if let Some(token) = find_token(&bundle.body) {
                *self.token.borrow_mut() = Some(token.clone());
                return Ok(token);
            }
            last = format!("no token in {script}");
        }
        Err(last)
    }

    fn authorized(&self, url: &str) -> Result<String, String> {
        let token = self.token()?;
        let header = format!("Bearer {token}");
        let mut headers = vec![
            ("Authorization", header.as_str()),
            ("Origin", ORIGIN),
            ("User-Agent", UA),
        ];
        if let Some(media) = self.media_token.as_deref() {
            headers.push(("media-user-token", media));
        }
        let response = self.http.get_with(url, &headers)?;
        if response.status != 200 {
            return Err(format!("Apple's catalogue answered {}", response.status));
        }
        Ok(response.body)
    }

    pub fn search(&self, term: &str) -> Result<Vec<Song>, String> {
        let url = format!(
            "{API}/us/search?term={}&types=songs&limit=10&l=en-US",
            encode_component(term)
        );
        let body = self.authorized(&url)?;
        parse_search(&body)
    }

    /// The TTML for one song, preferring a localisation when Apple has one.
    pub fn ttml(&self, id: &str) -> Result<Option<String>, String> {
        let url = format!("{API}/us/songs/{id}?include%5Bsongs%5D=syllable-lyrics&l=zh-hans-cn&extend=ttmlLocalizations");
        let body = self.authorized(&url)?;
        Ok(parse_ttml(&body))
    }

    pub fn best_match(
        &self,
        title: &str,
        artist: &str,
        duration_ms: Option<i64>,
        min_score: f32,
    ) -> Result<Option<Song>, String> {
        let mut results = self.search(&format!("{title} {artist}"))?;
        if results.is_empty() {
            results = self.search(title)?;
        }
        let mut best: Option<(f32, Song)> = None;
        for song in &results {
            let score = matcher::score_candidate(
                title,
                artist,
                duration_ms,
                &song.name,
                &song.artist,
                song.duration_ms,
            );
            if score < min_score {
                continue;
            }
            if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best = Some((score, song.clone()));
            }
        }
        if let Some((_, song)) = best {
            return Ok(Some(song));
        }

        // Apple romanises Chinese artists and serves traditional titles, so a
        // correct track can score below any sane threshold. Fall back to the
        // candidate that shares our duration and most of our title, which the
        // search has already narrowed to a handful.
        let fallback = results
            .into_iter()
            .filter(|song| match (duration_ms, song.duration_ms) {
                (Some(a), Some(b)) => (a - b).abs() <= 1_000,
                _ => false,
            })
            .find(|song| shares_title(title, &song.name));
        Ok(fallback)
    }
}

/// The `assets/index*.js` URLs a browse page references.
pub fn script_urls(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = html[from..].find("assets/index") {
        let start = from + rel;
        // Read until the path clearly ends.
        let rest = &html[start..];
        let end = rest
            .find(|c: char| c == '"' || c == '\'' || c == '<' || c == '>' || c.is_whitespace())
            .unwrap_or(rest.len());
        let path = &rest[..end];
        if path.ends_with(".js") && !path.contains("-legacy") {
            let url = if path.starts_with("https://") {
                path.to_string()
            } else if path.starts_with('/') {
                format!("{ORIGIN}{path}")
            } else {
                format!("{ORIGIN}/{path}")
            };
            if !out.contains(&url) {
                out.push(url);
            }
        }
        from = start + end.max(1);
    }
    out
}

/// The first `eyJ…` JWT in a bundle.
pub fn find_token(script: &str) -> Option<String> {
    let mut from = 0;
    while let Some(rel) = script[from..].find("eyJ") {
        let start = from + rel;
        let rest = &script[start..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'))
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        // A JWT is three dot-separated parts, each long enough to be real.
        let parts: Vec<&str> = candidate.split('.').collect();
        if parts.len() == 3 && parts.iter().all(|p| p.len() >= 8) {
            return Some(candidate.to_string());
        }
        from = start + 3;
    }
    None
}

#[derive(Deserialize)]
struct SearchResponse {
    results: Option<SearchResults>,
}

#[derive(Deserialize)]
struct SearchResults {
    songs: Option<SongList>,
}

#[derive(Deserialize)]
struct SongList {
    data: Option<Vec<SongItem>>,
}

#[derive(Deserialize)]
struct SongItem {
    id: Option<String>,
    attributes: Option<SongAttributes>,
}

#[derive(Deserialize)]
struct SongAttributes {
    name: Option<String>,
    #[serde(rename = "artistName")]
    artist_name: Option<String>,
    #[serde(rename = "albumName")]
    album_name: Option<String>,
    #[serde(rename = "durationInMillis")]
    duration_ms: Option<i64>,
}

fn parse_search(body: &str) -> Result<Vec<Song>, String> {
    let parsed: SearchResponse =
        serde_json::from_str(body).map_err(|e| format!("Apple's search is not JSON: {e}"))?;
    let items = parsed
        .results
        .and_then(|r| r.songs)
        .and_then(|s| s.data)
        .ok_or_else(|| "Apple's search has no songs".to_string())?;

    let mut songs = Vec::new();
    for item in items {
        let Some(id) = item.id else { continue };
        let Some(attributes) = item.attributes else {
            continue;
        };
        let Some(name) = attributes.name else {
            continue;
        };
        songs.push(Song {
            id,
            name,
            artist: attributes.artist_name.unwrap_or_default(),
            album: attributes.album_name.unwrap_or_default(),
            duration_ms: attributes.duration_ms.filter(|ms| *ms > 0),
        });
    }
    Ok(songs)
}

fn parse_ttml(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let attributes = value
        .get("data")?
        .get(0)?
        .get("relationships")?
        .get("syllable-lyrics")?
        .get("data")?
        .get(0)?
        .get("attributes")?;

    // A localisation is preferred, then the plain document.
    if let Some(localisations) = attributes
        .get("ttmlLocalizations")
        .and_then(|v| v.as_object())
    {
        for key in ["zh-Hans", "zh-hans-cn", "en-US", "en"] {
            if let Some(ttml) = localisations.get(key).and_then(|v| v.as_str()) {
                if ttml.contains("begin=") {
                    return Some(ttml.to_string());
                }
            }
        }
        for value in localisations.values() {
            if let Some(ttml) = value.as_str() {
                if ttml.contains("begin=") {
                    return Some(ttml.to_string());
                }
            }
        }
    }
    attributes
        .get("ttml")
        .and_then(|v| v.as_str())
        .filter(|ttml| ttml.contains("begin="))
        .map(|ttml| ttml.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r#"<script type="module" src="/assets/index-abc123.js"></script>
        <script src="/assets/index-legacy.js"></script>"#;

    #[test]
    fn script_urls_skip_the_legacy_bundle() {
        let urls = script_urls(HTML);
        assert_eq!(
            urls,
            vec!["https://music.apple.com/assets/index-abc123.js".to_string()]
        );
    }

    #[test]
    fn tokens_are_three_long_parts() {
        let script = r#"window.x={"token":"eyJhbGciOiJFUzI1NiIsImtpZCI6IlU0In0.eyJpc3MiOiJBcHBsZSJ9.c2lnbmF0dXJl"}"#;
        assert_eq!(
            find_token(script).as_deref(),
            Some("eyJhbGciOiJFUzI1NiIsImtpZCI6IlU0In0.eyJpc3MiOiJBcHBsZSJ9.c2lnbmF0dXJl")
        );
        assert_eq!(
            find_token("eyJnarbage"),
            None,
            "a single part is not a token"
        );
    }

    #[test]
    fn search_results_are_read() {
        let body = r#"{"results":{"songs":{"data":[
            {"id":"1440833098","attributes":{"name":"一步成诗","artistName":"王诗安",
             "albumName":"诗","durationInMillis":243000}},
            {"id":"2","attributes":{"name":"Other","artistName":"X"}}
        ]}}}"#;
        let songs = parse_search(body).expect("parses");
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].id, "1440833098");
        assert_eq!(songs[0].name, "一步成诗");
        assert_eq!(songs[0].artist, "王诗安");
        assert_eq!(songs[0].duration_ms, Some(243_000));
        assert_eq!(songs[1].duration_ms, None);
    }

    #[test]
    fn a_response_without_songs_is_an_error() {
        assert!(parse_search("{}").is_err());
        assert!(parse_search("nope").is_err());
    }

    #[test]
    fn ttml_is_read_from_relationships() {
        let body = r#"{"data":[{"relationships":{"syllable-lyrics":{"data":[
            {"attributes":{"ttml":"<tt><body><div><p begin=\"1.000\" end=\"2.000\">x</p></div></body></tt>"}}
        ]}}}]}"#;
        let ttml = parse_ttml(body).expect("ttml");
        assert!(ttml.contains("begin="));
    }

    #[test]
    fn a_localisation_wins_over_the_plain_document() {
        let body = r#"{"data":[{"relationships":{"syllable-lyrics":{"data":[
            {"attributes":{
                "ttml":"<tt>plain</tt>",
                "ttmlLocalizations":{"zh-Hans":"<tt><p begin=\"1.000\" end=\"2.000\">译</p></tt>"}
            }}
        ]}}}]}"#;
        let ttml = parse_ttml(body).expect("ttml");
        assert!(ttml.contains('译'));
    }

    #[test]
    fn a_document_without_timing_is_not_returned() {
        let body = r#"{"data":[{"relationships":{"syllable-lyrics":{"data":[
            {"attributes":{"ttml":"<tt>no timing here</tt>"}}
        ]}}}]}"#;
        assert_eq!(parse_ttml(body), None);
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use crate::winhttp::WinHttp;

    #[test]
    #[ignore = "hits music.apple.com"]
    fn live_token_search_and_ttml() {
        let client = Client::new(&WinHttp);
        match client.token() {
            Ok(token) => eprintln!(
                "token: {}… ({} chars)",
                &token[..token.len().min(24)],
                token.len()
            ),
            Err(e) => {
                eprintln!("token scrape failed: {e}");
                panic!("no token");
            }
        }

        let songs = match client.search("一步成诗 王诗安") {
            Ok(songs) => songs,
            Err(e) => {
                eprintln!("search failed: {e}");
                panic!("no search");
            }
        };
        eprintln!("results: {}", songs.len());
        for song in songs.iter().take(3) {
            eprintln!(
                "  {} - {} ({}) {}ms",
                song.artist,
                song.name,
                song.id,
                song.duration_ms.unwrap_or(0)
            );
        }

        for song in &songs {
            let score = matcher::score_candidate(
                "一步成诗",
                "王诗安",
                Some(198_540),
                &song.name,
                &song.artist,
                song.duration_ms,
            );
            eprintln!(
                "  score {score:.2} for {} - {} ({:?})",
                song.artist, song.name, song.duration_ms
            );
        }
        let song = client
            .best_match("一步成诗", "王诗安", Some(198_540), 0.4)
            .expect("match")
            .expect("a match");
        eprintln!("matched: {} - {}", song.artist, song.name);

        match client.ttml(&song.id).expect("ttml request") {
            Some(ttml) => {
                eprintln!("ttml: {} bytes", ttml.len());
                let lyrics = lyra_parse::parse(&ttml).expect("parses");
                eprintln!(
                    "parsed: {} lines, sync={:?}, first syllables={}",
                    lyrics.lines.len(),
                    lyrics.sync,
                    lyrics.lines.first().map(|l| l.syllables.len()).unwrap_or(0)
                );
            }
            None => eprintln!("no ttml for this song"),
        }
    }
}
/// Whether two titles share at least half their characters, ignoring case,
/// spaces and punctuation. 一步成诗 and 一步成詩 share three of four.
pub fn shares_title(a: &str, b: &str) -> bool {
    let clean = |text: &str| -> Vec<char> {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(|c| c.to_lowercase())
            .collect()
    };
    let left = clean(a);
    let right = clean(b);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    let mut remaining = right;
    let mut shared = 0usize;
    for ch in &left {
        if let Some(position) = remaining.iter().position(|c| c == ch) {
            remaining.remove(position);
            shared += 1;
        }
    }
    let longest = left.len().max(remaining.len() + shared);
    shared * 2 >= longest
}
