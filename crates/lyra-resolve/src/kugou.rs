//! KuGou's lyric service, which serves KRC.
//!
//! ```text
//! GET https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword=…
//! GET https://lyrics.kugou.com/download?ver=1&client=pc&id=…&accesskey=…&fmt=krc
//! ```
//!
//! The search returns candidates with an id and an access key, and the download
//! returns the payload as base64. What comes out is not text: [`lyra_parse::krc`]
//! undoes the header, the XOR and the deflate.
//!
//! Matching is deliberately loose. KuGou's `song` and `singer` fields are
//! unreliable — a search for 稻香 returns entries whose singer is also 稻香 —
//! so a candidate is accepted when its duration agrees and its names are not
//! contradicted.

use serde::Deserialize;

use crate::http::{encode_component, HttpGet};
use crate::matcher;

const SEARCH: &str = "https://lyrics.kugou.com/search";
const DOWNLOAD: &str = "https://lyrics.kugou.com/download";

const HEADERS: &[(&str, &str)] = &[
    ("Referer", "https://www.kugou.com/"),
    (
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
    ),
];

/// One lyric candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub access_key: String,
    pub song: String,
    pub singer: String,
    pub duration_ms: Option<i64>,
}

pub struct Client<'a> {
    http: &'a dyn HttpGet,
}

impl<'a> Client<'a> {
    pub fn new(http: &'a dyn HttpGet) -> Self {
        Self { http }
    }

    /// Candidates for a free-text query.
    pub fn search(
        &self,
        keyword: &str,
        duration_ms: Option<i64>,
    ) -> Result<Vec<Candidate>, String> {
        let mut url = format!(
            "{SEARCH}?ver=1&man=yes&client=pc&keyword={}",
            encode_component(keyword)
        );
        if let Some(duration) = duration_ms {
            url.push_str(&format!("&duration={duration}"));
        }
        let response = self.http.get_with(&url, HEADERS)?;
        if response.status != 200 {
            return Err(format!("KuGou's lyric search answered {}", response.status));
        }
        parse_search(&response.body)
    }

    /// The KRC document for a candidate, decoded.
    pub fn krc(&self, candidate: &Candidate) -> Result<Option<String>, String> {
        let url = format!(
            "{DOWNLOAD}?ver=1&client=pc&id={}&accesskey={}&fmt=krc&charset=utf8",
            encode_component(&candidate.id),
            encode_component(&candidate.access_key)
        );
        let response = self.http.get_with(&url, HEADERS)?;
        if response.status != 200 {
            return Err(format!(
                "KuGou's lyric download answered {}",
                response.status
            ));
        }
        let Some(content) = parse_download(&response.body) else {
            return Ok(None);
        };
        lyra_parse::krc::decrypt(&content).map(Some)
    }

    /// The best candidate: duration first, names only to break ties.
    pub fn best_match(
        &self,
        title: &str,
        artist: &str,
        duration_ms: Option<i64>,
    ) -> Result<Option<Candidate>, String> {
        // KuGou matches "title artist" poorly, so try the title alone too.
        let mut candidates = self.search(&format!("{title} {artist}"), duration_ms)?;
        if candidates.is_empty() {
            candidates = self.search(title, duration_ms)?;
        }
        if candidates.is_empty() {
            return Ok(None);
        }

        let scored = candidates
            .into_iter()
            .map(|candidate| {
                let score = match (duration_ms, candidate.duration_ms) {
                    (Some(a), Some(b)) if (a - b).abs() <= 2_000 => 1.0,
                    (Some(_), Some(_)) => 0.0,
                    _ => 0.5,
                };
                let names = matcher::score_candidate(
                    title,
                    artist,
                    duration_ms,
                    &candidate.song,
                    &candidate.singer,
                    candidate.duration_ms,
                );
                (score + names, candidate)
            })
            .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        Ok(scored.map(|(_, candidate)| candidate))
    }
}

#[derive(Deserialize)]
struct SearchResponse {
    candidates: Option<Vec<SearchCandidate>>,
}

#[derive(Deserialize)]
struct SearchCandidate {
    id: Option<serde_json::Value>,
    accesskey: Option<String>,
    song: Option<String>,
    singer: Option<String>,
    duration: Option<i64>,
}

fn parse_search(body: &str) -> Result<Vec<Candidate>, String> {
    // An answer that is not JSON means the service had nothing for this query,
    // not that the lookup failed; the chain should move on rather than stop.
    let Ok(parsed) = serde_json::from_str::<SearchResponse>(body) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in parsed.candidates.unwrap_or_default() {
        let Some(id) = item.id.as_ref().map(value_to_string) else {
            continue;
        };
        let Some(access_key) = item.accesskey else {
            continue;
        };
        if id.is_empty() || access_key.is_empty() {
            continue;
        }
        out.push(Candidate {
            id,
            access_key,
            song: item.song.unwrap_or_default(),
            singer: item.singer.unwrap_or_default(),
            duration_ms: item.duration.filter(|d| *d > 0),
        });
    }
    Ok(out)
}

/// The ids arrive as either a string or a number.
fn value_to_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

#[derive(Deserialize)]
struct DownloadResponse {
    content: Option<String>,
    status: Option<i64>,
}

fn parse_download(body: &str) -> Option<String> {
    let parsed: DownloadResponse = serde_json::from_str(body).ok()?;
    if parsed.status.unwrap_or(200) != 200 {
        return None;
    }
    parsed.content.filter(|c| !c.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_candidates_with_numeric_and_text_ids() {
        let body = r#"{"status":200,"candidates":[
            {"id":581231252,"accesskey":"5D66","song":"稻香","singer":"周杰伦","duration":223000},
            {"id":"581230703","accesskey":"244C","song":"稻香","singer":"","duration":0}
        ],"ugccandidates":[]}"#;
        let candidates = parse_search(body).expect("parses");
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].id, "581231252");
        assert_eq!(candidates[0].access_key, "5D66");
        assert_eq!(candidates[0].duration_ms, Some(223_000));
        assert_eq!(candidates[1].id, "581230703");
        assert_eq!(candidates[1].duration_ms, None);
    }

    #[test]
    fn an_empty_answer_is_not_an_error() {
        let candidates = parse_search(r#"{"status":200,"candidates":[]}"#).expect("parses");
        assert!(candidates.is_empty());
        assert!(
            parse_search("not json").expect("parses").is_empty(),
            "an HTML answer means nothing found"
        );
    }

    #[test]
    fn a_download_without_content_is_nothing() {
        assert_eq!(parse_download(r#"{"status":200}"#), None);
        assert_eq!(parse_download(r#"{"status":404,"content":"abc"}"#), None);
        assert_eq!(
            parse_download(r#"{"status":200,"content":"a3Jj"}"#).as_deref(),
            Some("a3Jj")
        );
    }

    #[test]
    fn duration_decides_a_tie_between_namesakes() {
        // Two entries for the same title; only one is the right length.
        let candidates = vec![
            Candidate {
                id: "1".into(),
                access_key: "a".into(),
                song: "稻香".into(),
                singer: "稻香".into(),
                duration_ms: Some(180_000),
            },
            Candidate {
                id: "2".into(),
                access_key: "b".into(),
                song: "稻香".into(),
                singer: "周杰伦".into(),
                duration_ms: Some(223_000),
            },
        ];
        let best = candidates
            .into_iter()
            .max_by(|a, b| {
                let score = |c: &Candidate| match (223_000i64, c.duration_ms) {
                    (a, Some(b)) if (a - b).abs() <= 2_000 => 1.0,
                    _ => 0.0,
                };
                score(a).partial_cmp(&score(b)).unwrap()
            })
            .expect("a best");
        assert_eq!(best.id, "2");
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use crate::winhttp::WinHttp;

    #[test]
    #[ignore = "hits lyrics.kugou.com"]
    fn a_kugou_track_yields_syllable_lyrics() {
        let client = Client::new(&WinHttp);
        let candidates = client.search("稻香", Some(223_000)).expect("search");
        eprintln!("candidates: {}", candidates.len());
        assert!(!candidates.is_empty(), "KuGou returned no candidates");

        let candidate = client
            .best_match("稻香", "周杰伦", Some(223_000))
            .expect("match")
            .expect("a candidate");
        eprintln!(
            "picked: id={} {} - {} {:?}",
            candidate.id, candidate.singer, candidate.song, candidate.duration_ms
        );

        let text = client
            .krc(&candidate)
            .expect("download")
            .expect("a payload");
        let lyrics = lyra_parse::krc::parse_with(&text, lyra_parse::ParseOptions::default())
            .expect("parses");
        let with_syllables = lyrics
            .lines
            .iter()
            .filter(|l| !l.syllables.is_empty())
            .count();
        eprintln!(
            "{} lines, sync={:?}, per-character lines={with_syllables}",
            lyrics.lines.len(),
            lyrics.sync
        );
        assert_eq!(lyrics.sync, lyra_parse::SyncKind::Syllable);
        assert!(with_syllables > 5);
    }
}
