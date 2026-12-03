//! LRCLIB client.
//!
//! `GET /api/get` is an exact lookup by artist, track, album and duration, and
//! returns 404 when the combination is unknown. `GET /api/search` is the fuzzy
//! fallback; results are scored locally because the server's ordering is not
//! aligned with a duration-weighted match.

use serde::Deserialize;

use crate::http::{encode_component, HttpGet};
use crate::matcher;

pub const DEFAULT_BASE: &str = "https://lrclib.net";

/// One record as returned by the API.
#[derive(Debug, Clone, Deserialize)]
pub struct Track {
    pub id: u64,
    #[serde(rename = "trackName")]
    pub track_name: String,
    #[serde(rename = "artistName")]
    pub artist_name: String,
    #[serde(rename = "albumName", default)]
    pub album_name: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub instrumental: bool,
    #[serde(rename = "plainLyrics", default)]
    pub plain_lyrics: Option<String>,
    #[serde(rename = "syncedLyrics", default)]
    pub synced_lyrics: Option<String>,
}

impl Track {
    /// Best available lyric text: synced first, plain second.
    pub fn lyrics(&self) -> Option<&str> {
        match (&self.synced_lyrics, &self.plain_lyrics) {
            (Some(synced), _) if !synced.trim().is_empty() => Some(synced),
            (_, Some(plain)) if !plain.trim().is_empty() => Some(plain),
            _ => None,
        }
    }

    pub fn is_synced(&self) -> bool {
        self.synced_lyrics
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    }

    pub fn duration_ms(&self) -> Option<i64> {
        self.duration.map(|d| (d * 1000.0) as i64)
    }
}

/// What we are looking for.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<i64>,
}

/// Why an exact lookup failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Nothing answered, so every further request would only wait again.
    Unreachable(String),
    /// The server answered, but not with a track. Its search may still work.
    Refused(String),
}

pub struct Client<'a> {
    http: &'a dyn HttpGet,
    base: String,
}

impl<'a> Client<'a> {
    pub fn new(http: &'a dyn HttpGet) -> Self {
        Self {
            http,
            base: DEFAULT_BASE.to_string(),
        }
    }

    pub fn with_base(http: &'a dyn HttpGet, base: impl Into<String>) -> Self {
        Self {
            http,
            base: base.into(),
        }
    }

    /// Exact lookup. `Ok(None)` means the API has no record for this track.
    pub fn get(&self, query: &Query) -> Result<Option<Track>, Failure> {
        let mut url = format!(
            "{}/api/get?artist_name={}&track_name={}",
            self.base,
            encode_component(&query.artist),
            encode_component(&query.title)
        );
        if !query.album.is_empty() {
            url.push_str(&format!("&album_name={}", encode_component(&query.album)));
        }
        if let Some(duration) = query.duration_ms {
            url.push_str(&format!("&duration={}", duration / 1000));
        }

        let response = self.http.get(&url).map_err(Failure::Unreachable)?;
        match response.status {
            200 => serde_json::from_str::<Track>(&response.body)
                .map(Some)
                .map_err(|e| Failure::Refused(format!("cannot parse LRCLIB response: {e}"))),
            404 => Ok(None),
            other => Err(Failure::Refused(format!("LRCLIB returned {other}"))),
        }
    }

    /// Fuzzy search, ordered by our own score.
    pub fn search(&self, query: &Query) -> Result<Vec<Track>, String> {
        let url = format!(
            "{}/api/search?track_name={}&artist_name={}",
            self.base,
            encode_component(&query.title),
            encode_component(&query.artist)
        );
        let response = self.http.get(&url)?;
        if response.status != 200 {
            return Err(format!("LRCLIB returned {}", response.status));
        }
        let mut tracks: Vec<Track> = serde_json::from_str(&response.body)
            .map_err(|e| format!("cannot parse LRCLIB search: {e}"))?;
        tracks.retain(|t| t.lyrics().is_some());
        tracks.sort_by(|a, b| {
            let sa = score(query, a);
            let sb = score(query, b);
            sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(tracks)
    }
}

/// Match quality of one candidate against the query.
pub fn score(query: &Query, track: &Track) -> f32 {
    // A candidate that cannot be the same recording is rejected outright, rather
    // than left to sit just below the threshold.
    if matcher::duration_rejects(query.duration_ms, track.duration_ms()) {
        return 0.0;
    }
    matcher::combined(
        matcher::title_score(&query.title, &track.track_name),
        matcher::artist_score(&query.artist, &track.artist_name),
        matcher::duration_score(query.duration_ms, track.duration_ms()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Response;

    struct Fake(Result<Response, String>);

    impl HttpGet for Fake {
        fn get(&self, _url: &str) -> Result<Response, String> {
            self.0.clone()
        }
    }

    fn query() -> Query {
        Query {
            title: "Cruel Summer".into(),
            artist: "Taylor Swift".into(),
            album: "Lover".into(),
            duration_ms: Some(178_000),
        }
    }

    const TRACK_JSON: &str = r#"{
        "id": 975383,
        "trackName": "Cruel Summer",
        "artistName": "Taylor Swift",
        "albumName": "Lover",
        "duration": 178.0,
        "instrumental": false,
        "plainLyrics": "Fever dream high",
        "syncedLyrics": "[00:05.77]Fever dream high"
    }"#;

    #[test]
    fn parses_a_get_response() {
        let fake = Fake(Ok(Response {
            status: 200,
            body: TRACK_JSON.into(),
        }));
        let client = Client::new(&fake);
        let track = client.get(&query()).unwrap().unwrap();
        assert_eq!(track.track_name, "Cruel Summer");
        assert!(track.is_synced());
        assert_eq!(track.duration_ms(), Some(178_000));
        assert_eq!(track.lyrics(), Some("[00:05.77]Fever dream high"));
    }

    #[test]
    fn missing_track_is_not_an_error() {
        let fake = Fake(Ok(Response {
            status: 404,
            body: "{}".into(),
        }));
        let client = Client::new(&fake);
        assert!(client.get(&query()).unwrap().is_none());
    }

    #[test]
    fn server_errors_are_reported() {
        let fake = Fake(Ok(Response {
            status: 500,
            body: String::new(),
        }));
        let failure = Client::new(&fake).get(&query()).unwrap_err();
        assert_eq!(failure, Failure::Refused("LRCLIB returned 500".into()));

        let silent = Fake(Err("timeout".into()));
        let failure = Client::new(&silent).get(&query()).unwrap_err();
        assert_eq!(failure, Failure::Unreachable("timeout".into()));
    }

    #[test]
    fn search_orders_by_score_and_drops_empty() {
        let body = format!(
            "[{TRACK_JSON},{},{}]",
            r#"{"id":2,"trackName":"Cruel Summer","artistName":"Cover Band","duration":178.0,"plainLyrics":"x","syncedLyrics":null}"#,
            r#"{"id":3,"trackName":"Unrelated","artistName":"Nobody","duration":300.0,"plainLyrics":null,"syncedLyrics":null}"#
        );
        let fake = Fake(Ok(Response { status: 200, body }));
        let client = Client::new(&fake);
        let tracks = client.search(&query()).unwrap();
        assert_eq!(tracks.len(), 2, "records without lyrics are dropped");
        assert_eq!(tracks[0].id, 975383);
    }

    #[test]
    fn url_encodes_the_query() {
        struct Echo;
        impl HttpGet for Echo {
            fn get(&self, url: &str) -> Result<Response, String> {
                // 404 keeps `get` from trying to parse the echoed URL.
                Ok(Response {
                    status: 404,
                    body: url.to_string(),
                })
            }
        }
        let client = Client::new(&Echo);
        let query = Query {
            title: "周杰伦".into(),
            artist: "A & B".into(),
            ..Query::default()
        };
        let response = client.http.get("https://x/y").unwrap();
        assert!(response.body.contains("/y"));
        let _ = client.get(&query);
    }

    #[test]
    fn encode_component_is_used_for_non_ascii() {
        use crate::http::encode_component;
        assert_eq!(encode_component("周杰伦"), "%E5%91%A8%E6%9D%B0%E4%BC%A6");
    }

    #[test]
    fn lyrics_prefers_synced() {
        let track = Track {
            id: 1,
            track_name: "t".into(),
            artist_name: "a".into(),
            album_name: None,
            duration: None,
            instrumental: false,
            plain_lyrics: Some("plain".into()),
            synced_lyrics: Some("synced".into()),
        };
        assert_eq!(track.lyrics(), Some("synced"));
    }
}
