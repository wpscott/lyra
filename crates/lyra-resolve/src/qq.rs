//! QQ Music lyric source.
//!
//! Two endpoints, both of which Lyricify-Lyrics-Helper (Apache-2.0) documents:
//!
//! ```text
//! POST https://u6.y.qq.com/cgi-bin/musicu.fcg                     (search)
//! POST https://c.y.qq.com/qqmusic/fcgi-bin/lyric_download.fcg     (QRC)
//! ```
//!
//! The lyric route answers XML wrapped in comments; the payload inside `orig`
//! is the hex that [`lyra_parse::qrc`] decrypts, and what comes out is the
//! per-character timing this project has been missing. When that route has
//! nothing, the older `fcg_query_lyric_new.fcg` endpoint returns base64 LRC.

use serde::Deserialize;

use crate::http::{encode_component, HttpGet};
use crate::matcher;

/// QQ's search endpoint. `u6` is the host the desktop client uses.
const SEARCH_URL: &str = "https://u6.y.qq.com/cgi-bin/musicu.fcg";

/// The XML route that carries QRC.
const LYRIC_URL: &str = "https://c.y.qq.com/qqmusic/fcgi-bin/lyric_download.fcg";

/// The older route, which carries line-synced LRC.
const LRC_URL: &str = "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg";

/// QQ checks the referer before answering.
const HEADERS: &[(&str, &str)] = &[
    ("Referer", "https://c.y.qq.com/"),
    (
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
    ),
];

const SEARCH_MODULE: &str = "music.search.SearchCgiService";

/// One search result.
#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub mid: String,
    /// The numeric id, which the QRC route needs rather than the mid.
    pub id: Option<i64>,
    pub name: String,
    pub artists: Vec<String>,
    pub duration_ms: Option<i64>,
}

impl Song {
    pub fn artist(&self) -> String {
        self.artists.join(" / ")
    }
}

pub struct Client<'a> {
    http: &'a dyn HttpGet,
    /// A logged-in session. QRC is not served without one, so the encrypted
    /// route is skipped entirely when this is absent.
    cookie: Option<String>,
}

impl<'a> Client<'a> {
    pub fn new(http: &'a dyn HttpGet) -> Self {
        Self { http, cookie: None }
    }

    /// Use a logged-in session, which is what QRC needs.
    pub fn with_cookie(mut self, cookie: Option<String>) -> Self {
        self.cookie = cookie.filter(|c| !c.trim().is_empty());
        self
    }

    /// Whether the caller has a session that could receive QRC.
    pub fn can_read_qrc(&self) -> bool {
        self.cookie.is_some()
    }

    /// The headers to send, with the cookie when there is one.
    fn headers(&self) -> Vec<(&str, &str)> {
        let mut headers = HEADERS.to_vec();
        if let Some(cookie) = self.cookie.as_deref() {
            headers.push(("Cookie", cookie));
        }
        headers
    }

    /// Search by free text.
    pub fn search(&self, keyword: &str) -> Result<Vec<Song>, String> {
        let body = format!(
            r#"{{"{module}":{{"method":"DoSearchForQQMusicDesktop","module":"{module}","param":{{"num_per_page":"20","page_num":"1","query":{query},"search_type":0}}}}}}"#,
            module = SEARCH_MODULE,
            query = json_string(keyword),
        );
        let mut attempt = 0;
        loop {
            let headers = self.headers();
            let response = self.http.post_form_with(SEARCH_URL, &body, &headers)?;
            if response.status != 200 {
                return Err(format!("QQ search answered {}", response.status));
            }
            let songs = parse_search(&response.body)?;
            // QQ answers with an empty list when requests arrive too close
            // together, so one retry after a breath.
            if !songs.is_empty() || attempt >= 1 {
                return Ok(songs);
            }
            attempt += 1;
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }

    /// The best result above a threshold, by title, artist and duration.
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
        for song in results {
            let score = matcher::score_candidate(
                title,
                artist,
                duration_ms,
                &song.name,
                &song.artist(),
                song.duration_ms,
            );
            if score < min_score {
                continue;
            }
            if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best = Some((score, song));
            }
        }
        Ok(best.map(|(_, song)| song))
    }

    /// The QRC document for a song, decrypted, when the service has one.
    ///
    /// This route keys on the numeric id; the mid route is the older one and
    /// only carries line-synced LRC.
    pub fn qrc(&self, song: &Song) -> Result<Option<String>, String> {
        let Some(id) = song.id else { return Ok(None) };
        let id = id.to_string();
        let body = format!(
            "version=15&miniversion=82&lrctype=4&musicid={}",
            encode_component(&id)
        );
        let headers = self.headers();
        let response = self.http.post_form_with(LYRIC_URL, &body, &headers)?;
        if response.status != 200 {
            return Err(format!("QQ lyric answered {}", response.status));
        }
        let xml = strip_comments(&response.body);
        let Some(payload) = element_text(&xml, "orig").or_else(|| element_text(&xml, "content"))
        else {
            return Ok(None);
        };
        let payload = payload.trim();
        if payload.is_empty() {
            return Ok(None);
        }

        // `orig` holds the encrypted hex; `content` holds base64 LRC.
        let text = if lyra_parse::qrc::is_encrypted(payload) {
            match lyra_parse::qrc::decrypt(payload) {
                Ok(decrypted) => decrypted,
                Err(_) => return Ok(None),
            }
        } else if let Some(decoded) = base64_decode(payload) {
            decoded
        } else {
            return Ok(None);
        };

        // The decrypted form is an XML wrapper whose lyric is an attribute.
        let text = extract_lyric_content(&text).unwrap_or(text);
        // This route also serves plain LRC through `content`; only a document
        // with `text(start,duration)` groups is QRC, and anything else is left
        // to the `lrc` call.
        if !has_syllable_groups(&text) {
            return Ok(None);
        }
        Ok(Some(text))
    }

    /// Line-synced LRC, for tracks whose QRC is missing.
    pub fn lrc(&self, mid: &str) -> Result<Option<String>, String> {
        let body = format!(
            "format=jsonp&callback=MusicJsonCallback_lrc&g_tk=5381&jsonpCallback=MusicJsonCallback_lrc&loginUin=0&hostUin=0&inCharset=utf8&outCharset=utf8&notice=0&platform=yqq&needNewCode=0&songmid={}",
            encode_component(mid)
        );
        let headers = self.headers();
        let response = self.http.post_form_with(LRC_URL, &body, &headers)?;
        if response.status != 200 {
            return Err(format!("QQ lrc answered {}", response.status));
        }
        let json = unwrap_jsonp(&response.body);
        let lyric: Option<String> = serde_json::from_str::<LrcResponse>(json)
            .ok()
            .and_then(|r| r.lyric);
        Ok(lyric
            .as_deref()
            .and_then(base64_decode)
            .filter(|text| !text.trim().is_empty()))
    }
}

#[derive(Deserialize)]
struct LrcResponse {
    lyric: Option<String>,
}

/// Whether a document carries at least one `text(start,duration)` group.
fn has_syllable_groups(text: &str) -> bool {
    let mut rest = text;
    while let Some(open) = rest.find('(') {
        let inner = &rest[open + 1..];
        let Some(close) = inner.find(')') else {
            return false;
        };
        let pair = &inner[..close];
        if pair.split_once(',').map(|(a, b)| {
            a.trim().bytes().all(|c| c.is_ascii_digit())
                && b.trim().bytes().all(|c| c.is_ascii_digit())
                && !a.trim().is_empty()
                && !b.trim().is_empty()
        }) == Some(true)
        {
            return true;
        }
        rest = &inner[close + 1..];
    }
    false
}

fn json_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Read the search results out of QQ's nested response.
fn parse_search(body: &str) -> Result<Vec<Song>, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("QQ search is not JSON: {e}"))?;
    let list = value
        .get(SEARCH_MODULE)
        .and_then(|m| m.get("data"))
        .and_then(|d| d.get("body"))
        .and_then(|b| b.get("song"))
        .and_then(|s| s.get("list"))
        .and_then(|l| l.as_array())
        .ok_or_else(|| "QQ search has no song list".to_string())?;

    let mut songs = Vec::new();
    for item in list {
        let Some(mid) = item.get("mid").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .or_else(|| item.get("title").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        let artists = item
            .get("singer")
            .and_then(|v| v.as_array())
            .map(|singers| {
                singers
                    .iter()
                    .filter_map(|s| s.get("name").and_then(|v| v.as_str()))
                    .map(unhighlight)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let duration_ms = item
            .get("interval")
            .and_then(|v| v.as_i64())
            .map(|seconds| seconds * 1000)
            .filter(|ms| *ms > 0);
        let id = item.get("id").and_then(|v| v.as_i64());
        songs.push(Song {
            mid: mid.to_string(),
            id,
            name: unhighlight(&name),
            artists,
            duration_ms,
        });
    }
    Ok(songs)
}

/// QQ marks matched text with `<em>`; that is not part of the title.
fn unhighlight(text: &str) -> String {
    text.replace("<em>", "")
        .replace("</em>", "")
        .trim()
        .to_string()
}

fn strip_comments(input: &str) -> String {
    input.replace("<!--", "").replace("-->", "")
}

/// The text of the first `<tag ...>...</tag>`.
fn element_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = xml.find(&open)?;
    let after_open = start + open.len();
    let gt = xml[after_open..].find('>')? + after_open + 1;
    let close = xml[gt..].find(&format!("</{tag}>"))? + gt;
    let mut text = &xml[gt..close];
    // A CDATA section is the payload itself.
    if let Some(inner) = text
        .trim()
        .strip_prefix("<![CDATA[")
        .and_then(|t| t.strip_suffix("]]>"))
    {
        text = inner;
    }
    Some(decode_entities(text.trim()))
}

/// The `LyricContent="..."` attribute of a decrypted QRC document.
fn extract_lyric_content(text: &str) -> Option<String> {
    let key = "LyricContent=\"";
    let start = text.find(key)? + key.len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    Some(decode_entities(&rest[..end]))
}

fn decode_entities(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Strip `callback(` and the trailing `)`.
fn unwrap_jsonp(body: &str) -> &str {
    let trimmed = body.trim();
    let Some(open) = trimmed.find('(') else {
        return trimmed;
    };
    let inner = &trimmed[open + 1..];
    inner.strip_suffix(')').map(str::trim_end).unwrap_or(inner)
}

/// Standard base64, which is what both lyric routes use for plain LRC.
fn base64_decode(input: &str) -> Option<String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut lookup = [255u8; 256];
    for (index, byte) in TABLE.iter().enumerate() {
        lookup[*byte as usize] = index as u8;
    }

    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut accumulator: u32 = 0;
    let mut bits = 0u32;
    for byte in input.bytes() {
        if byte == b'=' || byte.is_ascii_whitespace() {
            continue;
        }
        let value = lookup[byte as usize];
        if value == 255 {
            return None;
        }
        accumulator = (accumulator << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((accumulator >> bits) & 0xFF) as u8);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_search_shape() {
        let body = r#"{"music.search.SearchCgiService":{"code":0,"data":{"body":{"song":{"list":[
            {"mid":"001RaE0n4RrGX9","name":"<em>一步</em>成诗","interval":243,
             "singer":[{"name":"王诗安"}]},
            {"mid":"002","name":"Other","interval":0,"singer":[]}
        ]}}}}}"#;
        let songs = parse_search(body).expect("parses");
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].mid, "001RaE0n4RrGX9");
        assert_eq!(
            songs[0].name, "一步成诗",
            "the highlight markup is stripped"
        );
        assert_eq!(songs[0].artists, vec!["王诗安"]);
        assert_eq!(songs[0].duration_ms, Some(243_000));
        assert_eq!(songs[1].duration_ms, None, "zero is not a duration");
    }

    #[test]
    fn a_response_without_a_list_is_an_error() {
        assert!(parse_search("{}").is_err());
        assert!(parse_search("not json").is_err());
    }

    #[test]
    fn reads_elements_and_entities() {
        let xml = "<root><orig>a&amp;b</orig><content>c</content></root>";
        assert_eq!(element_text(xml, "orig").as_deref(), Some("a&b"));
        assert_eq!(element_text(xml, "content").as_deref(), Some("c"));
        assert_eq!(element_text(xml, "missing"), None);
    }

    #[test]
    fn reads_a_cdata_payload() {
        let xml = "<orig><![CDATA[deadbeef]]></orig>";
        assert_eq!(element_text(xml, "orig").as_deref(), Some("deadbeef"));
    }

    #[test]
    fn reads_the_lyric_attribute() {
        let doc = r#"<QrcInfos><LyricInfo><Lyric_1 LyricType="1" LyricContent="[0,100]a(0,100)"/></LyricInfo></QrcInfos>"#;
        assert_eq!(
            extract_lyric_content(doc).as_deref(),
            Some("[0,100]a(0,100)")
        );
        assert_eq!(extract_lyric_content("<x/>"), None);
    }

    #[test]
    fn only_documents_with_timing_groups_are_qrc() {
        assert!(has_syllable_groups("[0,100]a(0,100)b(100,50)"));
        assert!(!has_syllable_groups("[00:01.00]plain lrc"));
        assert!(!has_syllable_groups("(not,a,pair)"));
        assert!(!has_syllable_groups("(1,2"));
    }

    #[test]
    fn jsonp_is_unwrapped() {
        assert_eq!(
            unwrap_jsonp("MusicJsonCallback_lrc({\"a\":1})"),
            "{\"a\":1}"
        );
        assert_eq!(unwrap_jsonp("{\"a\":1}"), "{\"a\":1}");
    }

    #[test]
    fn base64_round_trips_ascii() {
        assert_eq!(base64_decode("aGVsbG8=").as_deref(), Some("hello"));
        assert_eq!(base64_decode("5LiA5q2l").as_deref(), Some("一步"));
        assert_eq!(base64_decode("!!!"), None);
    }

    #[test]
    fn strings_are_escaped_for_the_json_body() {
        assert_eq!(json_string("a\"b"), "\"a\\\"b\"");
        assert_eq!(json_string("一步"), "\"一步\"");
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use crate::http::Response;

    /// A transport that really talks to QQ, used only by the ignored test.
    struct Net;

    impl HttpGet for Net {
        fn can_post(&self) -> bool {
            true
        }

        fn get(&self, url: &str) -> Result<Response, String> {
            crate::winhttp::WinHttp.get(url)
        }

        fn post_form_with(
            &self,
            url: &str,
            body: &str,
            headers: &[(&str, &str)],
        ) -> Result<Response, String> {
            crate::winhttp::WinHttp.post_form_with(url, body, headers)
        }
    }

    #[test]
    #[ignore = "hits y.qq.com"]
    fn live_search_and_qrc() {
        let client = Client::new(&Net);
        // The search endpoint answers an empty list under throttling, so the
        // live test waits it out rather than failing on the first attempt.
        let mut songs = client.search("妈妈 我很好 安以轩").expect("search");
        for _ in 0..3 {
            if !songs.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(5));
            songs = client.search("妈妈 我很好 安以轩").expect("search");
        }
        assert!(!songs.is_empty(), "QQ returned no results");
        eprintln!(
            "first: mid={} name={} artist={} duration={:?}",
            songs[0].mid,
            songs[0].name,
            songs[0].artist(),
            songs[0].duration_ms
        );

        let song = client
            .best_match("妈妈 我很好", "安以轩", None, 0.5)
            .expect("match")
            .expect("a match");
        eprintln!("matched: {} - {}", song.artist(), song.name);

        let qrc = client.qrc(&song).expect("qrc request");
        match qrc {
            Some(text) => {
                let lyrics = lyra_parse::parse(&text).expect("parses");
                eprintln!(
                    "qrc: {} lines, sync={:?}, first={:?}",
                    lyrics.lines.len(),
                    lyrics.sync,
                    lyrics
                        .lines
                        .first()
                        .map(|l| (&l.text, l.start_ms, l.syllables.len()))
                );
                assert!(!lyrics.lines.is_empty());
            }
            None => eprintln!("no qrc for this track, falling back to lrc"),
        }

        if let Some(lrc) = client.lrc(&song.mid).expect("lrc request") {
            let lyrics = lyra_parse::parse(&lrc).expect("parses");
            eprintln!("lrc: {} lines, sync={:?}", lyrics.lines.len(), lyrics.sync);
        }
    }
}
#[cfg(test)]
mod live_qrc {
    use super::*;
    use crate::winhttp::WinHttp;

    #[test]
    #[ignore = "hits y.qq.com"]
    fn a_qq_track_yields_syllable_lyrics() {
        let client = Client::new(&WinHttp);
        let songs = client.search("妈妈 我很好 安以轩").expect("search");
        assert!(!songs.is_empty(), "QQ returned no results");
        let song = client
            .best_match("妈妈 我很好", "安以轩", None, 0.3)
            .expect("match")
            .expect("a match");

        let payload = client
            .qrc(&song)
            .expect("qrc request")
            .expect("a qrc payload");
        let lyrics = lyra_parse::qrc::parse_with(&payload, lyra_parse::ParseOptions::default())
            .expect("parses");
        eprintln!(
            "{} - {}: {} lines, sync={:?}",
            song.artist(),
            song.name,
            lyrics.lines.len(),
            lyrics.sync
        );
        let with_syllables = lyrics
            .lines
            .iter()
            .filter(|l| !l.syllables.is_empty())
            .count();
        eprintln!("lines with per-character timing: {with_syllables}");
        assert_eq!(lyrics.sync, lyra_parse::SyncKind::Syllable);
        assert!(
            with_syllables > 5,
            "expected syllable timing, not line timing"
        );
    }
}
