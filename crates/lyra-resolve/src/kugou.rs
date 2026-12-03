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
//! so the duration decides between namesakes. Loose is not unconditional: the
//! title still has to match, or the first unrelated song of about the right
//! length would be taken.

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

    /// The best candidate above a threshold: duration first, then names, and then
    /// the order KuGou sends them in.
    pub fn best_match(
        &self,
        title: &str,
        artist: &str,
        duration_ms: Option<i64>,
        min_score: f32,
    ) -> Result<Option<Candidate>, String> {
        let mut best: Option<(f32, Candidate)> = None;
        for words in spellings(title, artist) {
            let candidates = match self.search(&words, duration_ms) {
                // What an earlier search led to still counts.
                Err(_) if best.is_some() => break,
                answer => answer?,
            };
            for candidate in candidates {
                let names = matcher::score_candidate(
                    title,
                    artist,
                    duration_ms,
                    &candidate.song,
                    &candidate.singer,
                    candidate.duration_ms,
                );
                if names < min_score {
                    continue;
                }
                let length = match same_length(duration_ms, candidate.duration_ms) {
                    Some(true) => 1.0,
                    Some(false) => 0.0,
                    None => 0.5,
                };
                let score = length + names;
                if best.as_ref().map_or(true, |(most, _)| score > *most) {
                    best = Some((score, candidate));
                }
            }
            // A song of another length may be another recording, so it only counts
            // when no other words lead to a better one.
            let settled = best.as_ref().map_or(false, |(_, found)| {
                duration_ms.is_none() || same_length(duration_ms, found.duration_ms) == Some(true)
            });
            if settled {
                break;
            }
        }
        Ok(best.map(|(_, candidate)| candidate))
    }
}

/// Whether two lengths belong to one recording, when both are known.
fn same_length(a: Option<i64>, b: Option<i64>) -> Option<bool> {
    Some((a? - b?).abs() <= 2_000)
}

/// What to search for, the most promising words first.
///
/// KuGou compares them as they are, down to upper and lower case, and knows best what
/// its own programs ask for: "artist - title", with `、` between two artists. "AC/DC"
/// only looks like two. The other words find fewer songs, but which of them find one
/// has changed before.
fn spellings(title: &str, artist: &str) -> Vec<String> {
    let (title, artist) = (title.trim(), artist.trim());
    let mut spellings = Vec::new();
    if !artist.is_empty() {
        let joined = matcher::components(artist).join("、");
        spellings.push(format!("{joined} - {title}"));
        spellings.push(format!("{artist} - {title}"));
        spellings.push(format!("{title} {artist}"));
    }
    spellings.push(title.to_string());
    spellings.dedup();
    spellings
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
    use crate::http::Response;
    use std::sync::Mutex;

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

    struct Fake(&'static str);

    impl HttpGet for Fake {
        fn get(&self, _url: &str) -> Result<Response, String> {
            Ok(Response {
                status: 200,
                body: self.0.to_string(),
            })
        }
    }

    fn best(body: &'static str, duration_ms: Option<i64>) -> Option<Candidate> {
        Client::new(&Fake(body))
            .best_match("稻香", "周杰伦", duration_ms, 0.55)
            .expect("an answer")
    }

    #[test]
    fn duration_decides_a_tie_between_namesakes() {
        // Two entries for the same title; only one is the right length.
        let body = r#"{"candidates":[
            {"id":1,"accesskey":"a","song":"稻香","singer":"周杰伦","duration":228000},
            {"id":2,"accesskey":"b","song":"稻香","singer":"稻香","duration":223000}
        ]}"#;
        assert_eq!(best(body, Some(223_000)).expect("a best").id, "2");

        // Of two with the right length it is the one by the right singer.
        let body = r#"{"candidates":[
            {"id":1,"accesskey":"a","song":"稻香","singer":"稻香","duration":223000},
            {"id":2,"accesskey":"b","song":"稻香","singer":"周杰伦","duration":223503}
        ]}"#;
        assert_eq!(best(body, Some(223_000)).expect("a best").id, "2");
    }

    #[test]
    fn the_first_of_equal_candidates_is_taken() {
        // KuGou sorts them: what users uploaded comes last.
        let body = r#"{"candidates":[
            {"id":1,"accesskey":"a","song":"稻香","singer":"周杰伦","duration":223000},
            {"id":2,"accesskey":"b","song":"稻香","singer":"周杰伦","duration":223503},
            {"id":3,"accesskey":"c","song":"稻香","singer":"周杰伦","duration":223817}
        ]}"#;
        assert_eq!(best(body, Some(223_000)).expect("a best").id, "1");
        assert_eq!(best(body, None).expect("a best").id, "1");
    }

    /// A KuGou that has an answer to some words only, exactly as they are here.
    struct Exact<'a> {
        answers: &'a [(&'a str, &'a str)],
        asked: Mutex<Vec<String>>,
    }

    impl HttpGet for Exact<'_> {
        fn get(&self, url: &str) -> Result<Response, String> {
            let asked = url.split("keyword=").nth(1).expect("a search");
            let asked = asked.split('&').next().unwrap_or_default().to_string();
            let mut answers = self.answers.iter();
            let answer = answers.find(|(words, _)| encode_component(words) == asked);
            self.asked.lock().unwrap().push(asked);
            match answer.map_or(r#"{"candidates":[]}"#, |(_, body)| body) {
                "no route" => Err("no route".to_string()),
                body => Ok(Response {
                    status: 200,
                    body: body.to_string(),
                }),
            }
        }
    }

    /// Whether a song is found, and how many searches that takes.
    fn searches(title: &str, artist: &str, answers: &[(&str, &str)]) -> (bool, usize) {
        let net = Exact {
            answers,
            asked: Mutex::default(),
        };
        let found = Client::new(&net).best_match(title, artist, None, 0.55);
        let asked = net.asked.lock().unwrap().len();
        (found.expect("an answer").is_some(), asked)
    }

    #[test]
    fn the_first_search_uses_the_words_of_kugous_own_programs() {
        for (title, artist, singer, words) in [
            ("稻香", "周杰伦", "周杰伦", "周杰伦 - 稻香"),
            ("Time", "Pink Floyd", "Pink Floyd", "Pink Floyd - Time"),
            (
                "Shallow",
                "Lady Gaga & Bradley Cooper",
                "Lady Gaga、Bradley Cooper",
                "Lady Gaga、Bradley Cooper - Shallow",
            ),
            (
                "千里之外",
                "周杰伦/费玉清",
                "周杰伦、费玉清",
                "周杰伦、费玉清 - 千里之外",
            ),
            ("稻香", " ", "周杰伦", "稻香"),
        ] {
            let body = format!(
                r#"{{"candidates":[{{"id":1,"accesskey":"a","song":"{title}","singer":"{singer}"}}]}}"#
            );
            let found = searches(title, artist, &[(words, &body)]);
            assert_eq!(found, (true, 1), "{artist}: {title}");
        }
    }

    #[test]
    fn the_search_goes_on_until_the_song_turns_up() {
        let song = r#"{"candidates":[
            {"id":1,"accesskey":"a","song":"Thunderstruck","singer":"AC/DC"}
        ]}"#;
        let another = r#"{"candidates":[
            {"id":2,"accesskey":"b","song":"Back in Black","singer":"AC/DC"}
        ]}"#;
        let first = ("AC、DC - Thunderstruck", another);
        for (count, words) in [
            (2, "AC/DC - Thunderstruck"),
            (3, "Thunderstruck AC/DC"),
            (4, "Thunderstruck"),
        ] {
            let found = searches("Thunderstruck", "AC/DC", &[first, (words, song)]);
            assert_eq!(found, (true, count), "{words}");
        }
        assert_eq!(searches("Thunderstruck", "AC/DC", &[first]), (false, 4));
        assert_eq!(searches("稻香", "周杰伦", &[]), (false, 3));
        assert_eq!(searches("稻香", "", &[]), (false, 1));
    }

    #[test]
    fn a_song_of_another_length_is_only_a_second_choice() {
        let other = r#"{"candidates":[
            {"id":1,"accesskey":"a","song":"The Sound of Silence","singer":"Simon、Garfunkel","duration":181565}
        ]}"#;
        let right = r#"{"candidates":[
            {"id":2,"accesskey":"b","song":"The Sound of Silence","singer":"Simon & Garfunkel","duration":185000}
        ]}"#;
        let ask = |answers: &[(&str, &str)]| {
            let net = Exact {
                answers,
                asked: Mutex::default(),
            };
            let (title, artist) = ("The Sound of Silence", "Simon & Garfunkel");
            let found = Client::new(&net).best_match(title, artist, Some(185_000), 0.55);
            let asked = net.asked.lock().unwrap().len();
            let id = found.map(|found| found.map_or(String::new(), |found| found.id));
            (id.unwrap_or_else(|error| error), asked)
        };
        let joined = ("Simon、Garfunkel - The Sound of Silence", other);
        let given = "Simon & Garfunkel - The Sound of Silence";
        assert_eq!(ask(&[joined, (given, right)]), ("2".to_string(), 2));
        // A length that KuGou does not know is not the right one either.
        let unknown = other.replace("181565", "0");
        let found = ask(&[(joined.0, &unknown), (given, right)]);
        assert_eq!(found, ("2".to_string(), 2));
        // When there is nothing better, it has to do.
        assert_eq!(ask(&[joined]), ("1".to_string(), 4));
        // It is not lost either when one of the later searches fails.
        assert_eq!(ask(&[joined, (given, "no route")]), ("1".to_string(), 2));
        assert_eq!(ask(&[(given, "no route")]), ("no route".to_string(), 2));
    }

    #[test]
    fn an_unreliable_singer_does_not_reject_the_right_title() {
        let body = r#"{"candidates":[
            {"id":1,"accesskey":"a","song":"稻香","singer":"稻香","duration":0}
        ]}"#;
        assert!(best(body, Some(223_000)).is_some());
    }

    #[test]
    fn an_unrelated_song_is_not_a_match() {
        // The only candidate, at exactly the right length, and still wrong.
        let body = r#"{"candidates":[
            {"id":1,"accesskey":"a","song":"Totally Unrelated","singer":"Nobody","duration":223000}
        ]}"#;
        assert_eq!(best(body, Some(223_000)), None);
        assert_eq!(best(body, None), None);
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
        for (title, artist, duration_ms) in [
            ("稻香", "周杰伦", 223_000),
            // Found only with `、` between the two, and only without it.
            ("Shallow", "Lady Gaga & Bradley Cooper", 215_733),
            ("The Sound of Silence", "Simon & Garfunkel", 185_000),
        ] {
            let candidate = client
                .best_match(title, artist, Some(duration_ms), 0.55)
                .expect("match")
                .expect("a candidate");
            eprintln!(
                "picked: id={} {} - {} {:?}",
                candidate.id, candidate.singer, candidate.song, candidate.duration_ms
            );
            let length = same_length(Some(duration_ms), candidate.duration_ms);
            assert_eq!(length, Some(true), "{title}");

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
}
