//! NetEase Cloud Music lyric source.
//!
//! Two anonymous endpoints, both plain JSON over GET:
//!
//! ```text
//! GET /api/search/get?s={keyword}&type=1&limit=10&offset=0
//! GET /api/song/lyric?id={id}&lv=-1&kv=-1&tv=-1
//! ```
//!
//! The lyric response carries the plain LRC, a translation, and sometimes a
//! romanisation and a word-level YRC track. Search results carry the duration,
//! which is what separates a studio take from a live one.
//!
//! The authenticated `weapi` endpoints are not used: they answer
//! `{"code":50000005}` without a logged-in cookie, while these open endpoints
//! return the same documents.

use serde::Deserialize;

use crate::http::{encode_component, HttpGet};
use crate::matcher;

pub const BASE: &str = "https://music.163.com";

/// Some requests are refused without a same-origin referer.
const HEADERS: &[(&str, &str)] = &[
    ("Referer", "https://music.163.com/"),
    (
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
    ),
    ("Cookie", "os=pc; appver=8.9.70"),
];

/// One search result.
#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub id: i64,
    pub name: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_ms: Option<i64>,
}

impl Song {
    /// All artists joined the way a file name would spell them.
    pub fn artist(&self) -> String {
        self.artists.join(" / ")
    }
}

/// The lyric documents one track offers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lyric {
    pub lrc: String,
    pub translation: Option<String>,
    pub roman: Option<String>,
    pub word_level: Option<String>,
}

impl Lyric {
    pub fn is_empty(&self) -> bool {
        self.lrc.trim().is_empty()
    }

    /// The text to hand the parser.
    ///
    /// Translation lines carry the same timestamps as the original, and the
    /// parser merges a same-timestamp pair into a line plus its translation, so
    /// appending the translation is all the wiring it needs.
    pub fn combined(&self) -> String {
        let mut text = self.lrc.clone();
        if let Some(translation) = &self.translation {
            if !translation.trim().is_empty() {
                text.push('\n');
                text.push_str(translation);
            }
        }
        text
    }
}

pub struct Client<'a> {
    http: &'a dyn HttpGet,
    base: String,
}

impl<'a> Client<'a> {
    pub fn new(http: &'a dyn HttpGet) -> Self {
        Self {
            http,
            base: BASE.to_string(),
        }
    }

    pub fn with_base(http: &'a dyn HttpGet, base: impl Into<String>) -> Self {
        Self {
            http,
            base: base.into(),
        }
    }

    /// Search for `keyword`. Ordering is the server's; callers score the results.
    pub fn search(&self, keyword: &str, limit: usize) -> Result<Vec<Song>, String> {
        let url = format!(
            "{}/api/search/get?s={}&type=1&limit={}&offset=0",
            self.base,
            encode_component(keyword),
            limit.max(1)
        );
        let response = self.http.get_with(&url, HEADERS)?;
        if response.status != 200 {
            return Err(format!("netease returned {}", response.status));
        }
        let parsed: SearchResponse = serde_json::from_str(&response.body)
            .map_err(|e| format!("cannot parse netease search: {e}"))?;
        Ok(parsed
            .result
            .map(|result| result.songs.into_iter().map(Song::from).collect())
            .unwrap_or_default())
    }

    /// Fetch the lyric documents for one track id.
    pub fn lyric(&self, id: i64) -> Result<Option<Lyric>, String> {
        let url = format!("{}/api/song/lyric?id={id}&lv=-1&kv=-1&tv=-1", self.base);
        let response = self.http.get_with(&url, HEADERS)?;
        if response.status != 200 {
            return Err(format!("netease returned {}", response.status));
        }
        let parsed: LyricResponse = serde_json::from_str(&response.body)
            .map_err(|e| format!("cannot parse netease lyric: {e}"))?;
        if parsed.code != 200 {
            return Ok(None);
        }
        let lyric = Lyric {
            lrc: parsed.lrc.map(|l| l.lyric).unwrap_or_default(),
            translation: parsed
                .tlyric
                .map(|l| l.lyric)
                .filter(|t| !t.trim().is_empty()),
            roman: parsed
                .romalrc
                .map(|l| l.lyric)
                .filter(|t| !t.trim().is_empty()),
            word_level: parsed.yrc.map(|l| l.lyric).filter(|t| !t.trim().is_empty()),
        };
        if lyric.is_empty() {
            Ok(None)
        } else {
            Ok(Some(lyric))
        }
    }

    /// Search, score, and take the best candidate above `min_score`.
    pub fn best_match(
        &self,
        title: &str,
        artist: &str,
        duration_ms: Option<i64>,
        min_score: f32,
    ) -> Result<Option<Song>, String> {
        let keyword = format!("{title} {artist}");
        let songs = self.search(&keyword, 10)?;
        let mut best: Option<(f32, Song)> = None;
        for song in songs {
            if matcher::duration_rejects(duration_ms, song.duration_ms) {
                continue;
            }
            let score = matcher::combined(
                matcher::title_score(title, &song.name),
                matcher::artist_score(artist, &song.artist()),
                matcher::duration_score(duration_ms, song.duration_ms),
            );
            if score < min_score {
                continue;
            }
            if best
                .as_ref()
                .map(|(current, _)| score > *current)
                .unwrap_or(true)
            {
                best = Some((score, song));
            }
        }
        Ok(best.map(|(_, song)| song))
    }
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    result: Option<SearchResult>,
}

#[derive(Deserialize)]
struct SearchResult {
    #[serde(default)]
    songs: Vec<ApiSong>,
}

#[derive(Deserialize)]
struct ApiSong {
    #[serde(default)]
    id: i64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    artists: Vec<ApiArtist>,
    #[serde(default)]
    album: Option<ApiAlbum>,
    #[serde(default)]
    duration: Option<i64>,
}

#[derive(Deserialize)]
struct ApiArtist {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct ApiAlbum {
    #[serde(default)]
    name: String,
}

impl From<ApiSong> for Song {
    fn from(value: ApiSong) -> Self {
        Self {
            id: value.id,
            name: value.name,
            artists: value.artists.into_iter().map(|a| a.name).collect(),
            album: value.album.map(|a| a.name).unwrap_or_default(),
            duration_ms: value.duration.filter(|d| *d > 0),
        }
    }
}

#[derive(Deserialize)]
struct LyricResponse {
    #[serde(default)]
    code: i64,
    lrc: Option<LyricText>,
    tlyric: Option<LyricText>,
    romalrc: Option<LyricText>,
    yrc: Option<LyricText>,
}

#[derive(Deserialize)]
struct LyricText {
    #[serde(default)]
    lyric: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Response;

    #[test]
    fn combining_puts_the_translation_after_the_text() {
        let lyric = Lyric {
            lrc: "[00:01.00]line".to_string(),
            translation: Some("[00:01.00]翻译".to_string()),
            ..Lyric::default()
        };
        assert_eq!(lyric.combined(), "[00:01.00]line\n[00:01.00]翻译");
    }

    #[test]
    fn an_empty_translation_is_not_appended() {
        let lyric = Lyric {
            lrc: "[00:01.00]x".to_string(),
            translation: Some("  ".to_string()),
            ..Lyric::default()
        };
        assert_eq!(lyric.combined(), "[00:01.00]x");
    }

    struct Fake(Response);

    impl HttpGet for Fake {
        fn get(&self, _url: &str) -> Result<Response, String> {
            Ok(self.0.clone())
        }
    }

    fn client_with(body: &str) -> Client<'static> {
        let fake: &'static Fake = Box::leak(Box::new(Fake(Response {
            status: 200,
            body: body.to_string(),
        })));
        Client::new(fake)
    }

    #[test]
    fn parses_a_search_response() {
        let body = r#"{"code":200,"result":{"songs":[
            {"id":123,"name":"雨爱","artists":[{"name":"杨丞琳"}],"album":{"name":"雨爱"},"duration":260480},
            {"id":124,"name":"雨爱 (Live)","artists":[{"name":"杨丞琳"}],"album":{"name":"Live"},"duration":261000}
        ]}}"#;
        let songs = client_with(body).search("雨爱 杨丞琳", 10).unwrap();
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].id, 123);
        assert_eq!(songs[0].artist(), "杨丞琳");
        assert_eq!(songs[0].album, "雨爱");
        assert_eq!(songs[0].duration_ms, Some(260_480));
    }

    #[test]
    fn parses_a_lyric_response_with_translation() {
        let body = r#"{"code":200,
            "lrc":{"lyric":"[00:01.00]line"},
            "tlyric":{"lyric":"[00:01.00]翻译"},
            "romalrc":{"lyric":""}}"#;
        let lyric = client_with(body).lyric(123).unwrap().expect("a lyric");
        assert_eq!(lyric.lrc, "[00:01.00]line");
        assert_eq!(lyric.translation.as_deref(), Some("[00:01.00]翻译"));
        assert!(lyric.roman.is_none(), "an empty romanisation is dropped");
        assert!(lyric.word_level.is_none());
    }

    #[test]
    fn an_empty_lyric_is_none() {
        let body = r#"{"code":200,"lrc":{"lyric":""},"tlyric":{"lyric":""}}"#;
        assert!(client_with(body).lyric(1).unwrap().is_none());
    }

    #[test]
    fn the_best_match_ignores_a_far_off_duration() {
        let body = r#"{"code":200,"result":{"songs":[
            {"id":1,"name":"Song","artists":[{"name":"Artist"}],"album":{"name":""},"duration":260000},
            {"id":2,"name":"Song","artists":[{"name":"Artist"}],"album":{"name":""},"duration":180000}
        ]}}"#;
        let song = client_with(body)
            .best_match("Song", "Artist", Some(261_000), 0.55)
            .unwrap()
            .expect("a match");
        assert_eq!(song.id, 1);
    }

    #[test]
    #[ignore = "talks to the live API"]
    fn live_search_and_lyric() {
        let http = crate::winhttp::WinHttp;
        let client = Client::new(&http);
        let songs = client.search("雨爱 杨丞琳", 5).expect("search");
        assert!(!songs.is_empty(), "the search should find something");
        let song = &songs[0];
        println!(
            "found: {} - {} ({:?} ms)",
            song.artist(),
            song.name,
            song.duration_ms
        );
        let lyric = client.lyric(song.id).expect("lyric").expect("a lyric");
        println!(
            "lrc lines: {}, translation: {}, word level: {}",
            lyric.lrc.lines().count(),
            lyric.translation.is_some(),
            lyric.word_level.is_some()
        );
        assert!(lyric.lrc.lines().count() > 5);
    }
}

/// eapi: the signed transport the client uses, and the only one that carries
/// NetEase's word-level YRC.
///
/// ```text
/// message = "nobody" + path + "use" + json + "md5forencrypt"
/// digest  = md5(message)
/// data    = path + "-36cd479b6b5-" + json + "-36cd479b6b5-" + digest
/// params  = AES-128-ECB(data, "e82ckenh8dichen8") as uppercase hex
/// ```
pub mod eapi {
    use aes::cipher::{BlockEncrypt, KeyInit};
    use aes::Aes128;
    use md5::{Digest, Md5};
    use serde::Deserialize;

    use crate::http::HttpGet;

    const KEY: &[u8; 16] = b"e82ckenh8dichen8";
    const SEPARATOR: &str = "-36cd479b6b5-";

    /// The host the client posts to.
    const HOST: &str = "https://interface.music.163.com/eapi";

    /// The user agent the mobile client sends; the server varies its answer.
    const HEADERS: &[(&str, &str)] = &[
        (
            "User-Agent",
            "NeteaseMusic/9.1.65.240927161425(9001065);Dalvik/2.1.0 (Linux; U; Android 14)",
        ),
        ("Cookie", "os=android; appver=9.1.65; osver=14"),
        ("Content-Type", "application/x-www-form-urlencoded"),
    ];

    /// Hex-encode uppercase, which is what the flag expects.
    fn hex_upper(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            out.push_str(&format!("{byte:02X}"));
        }
        out
    }

    /// Sign a request body for one eapi path.
    pub fn sign(path: &str, json: &str) -> String {
        let mut hasher = Md5::new();
        hasher.update(format!("nobody{path}use{json}md5forencrypt").as_bytes());
        let digest = hex_upper(&hasher.finalize());
        let data = format!("{path}{SEPARATOR}{json}{SEPARATOR}{digest}");

        let cipher = Aes128::new(KEY.into());
        let mut padded = data.into_bytes();
        let padding = 16 - padded.len() % 16;
        padded.extend(std::iter::repeat(padding as u8).take(padding));
        for chunk in padded.chunks_mut(16) {
            let block: &mut [u8; 16] = chunk.try_into().expect("a whole block");
            cipher.encrypt_block(block.into());
        }
        hex_upper(&padded)
    }

    #[derive(Deserialize)]
    struct LyricResponse {
        yrc: Option<Track>,
        lrc: Option<Track>,
    }

    #[derive(Deserialize)]
    struct Track {
        lyric: Option<String>,
    }

    /// Ask for the word-level track of one song.
    ///
    /// Returns `None` when the song has no YRC, which is the common case: the
    /// field is per-song coverage, not an entitlement.
    pub fn yrc(http: &dyn HttpGet, id: i64) -> Result<Option<String>, String> {
        let path = "/api/song/lyric/v1";
        let json = format!(
            r#"{{"id":{id},"cp":false,"lv":0,"tv":0,"rv":0,"kv":0,"yv":0,"ytv":0,"yrv":0}}"#
        );
        let body = format!("params={}", sign(path, &json));
        let url = format!("{HOST}/song/lyric/v1");
        let response = http.post_form_with(&url, &body, HEADERS)?;
        if response.status != 200 {
            return Err(format!("NetEase eapi answered {}", response.status));
        }
        let parsed: LyricResponse = serde_json::from_str(&response.body)
            .map_err(|e| format!("NetEase eapi is not JSON: {e}"))?;
        let text = parsed.yrc.and_then(|t| t.lyric).unwrap_or_default();
        let _ = parsed.lrc;
        Ok(if text.trim().is_empty() {
            None
        } else {
            Some(text)
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn signing_is_deterministic_and_uppercase() {
            let signed = sign("/api/song/lyric/v1", r#"{"id":1}"#);
            assert_eq!(signed, sign("/api/song/lyric/v1", r#"{"id":1}"#));
            assert!(signed.chars().all(|c| c.is_ascii_hexdigit()));
            assert_eq!(signed, signed.to_uppercase());
            assert_eq!(signed.len() % 32, 0, "AES blocks are 32 hex characters");
        }

        #[test]
        fn a_different_body_signs_differently() {
            assert_ne!(
                sign("/api/song/lyric/v1", r#"{"id":1}"#),
                sign("/api/song/lyric/v1", r#"{"id":2}"#)
            );
        }
    }
}
#[cfg(test)]
mod live_eapi {
    use crate::winhttp::WinHttp;

    #[test]
    #[ignore = "hits interface.music.163.com"]
    fn a_song_with_word_timing_yields_syllables() {
        let yrc = super::eapi::yrc(&WinHttp, 1901371647).expect("request");
        let text = yrc.expect("孤勇者 has a word-level track");
        eprintln!("yrc chars: {}", text.len());
        assert!(lyra_parse::yrc::looks_like_yrc(&text));

        let lyrics = lyra_parse::parse(&text).expect("parses");
        let with_words = lyrics
            .lines
            .iter()
            .filter(|l| !l.syllables.is_empty())
            .count();
        eprintln!(
            "{} lines, sync={:?}, word-level lines={with_words}",
            lyrics.lines.len(),
            lyrics.sync
        );
        assert_eq!(lyrics.sync, lyra_parse::SyncKind::Syllable);
        assert!(with_words > 10);
    }

    #[test]
    #[ignore = "hits interface.music.163.com"]
    fn a_song_without_word_timing_reports_none() {
        let yrc = super::eapi::yrc(&WinHttp, 186016).expect("request");
        assert!(yrc.is_none(), "晴天 has no word-level track");
    }
}
