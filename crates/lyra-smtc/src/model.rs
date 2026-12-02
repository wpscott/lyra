//! Platform-independent pieces: event types and the filetime arithmetic that
//! turns `TimelineProperties.LastUpdatedTime` into an age in microseconds.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

/// 100 ns intervals between 1601-01-01 and 1970-01-01.
const EPOCH_DIFFERENCE_100NS: i64 = 116_444_736_000_000_000;

/// Reports older than this are treated as this old.
///
/// A player that never updates its timeline would otherwise produce an age of
/// minutes and drag the clock forward by that amount on every sample.
pub const MAX_AGE_US: i64 = 2_000_000;

/// Metadata for the current track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Track length reported by the timeline, when the player exposes one.
    pub duration_ms: Option<i64>,
    /// Source app user model id, for diagnostics.
    pub app: String,
    /// Whether the session exposes artwork. Fetching it is deferred.
    pub has_art: bool,
}

impl MediaInfo {
    pub fn is_empty(&self) -> bool {
        self.title.is_empty() && self.artist.is_empty()
    }

    /// A stable key for lyric lookup, ignoring the album.
    pub fn key(&self) -> String {
        format!(
            "{}|{}|{}",
            normalize(&self.title),
            normalize(&self.artist),
            self.duration_ms.unwrap_or(0)
        )
    }
}

fn normalize(s: &str) -> String {
    s.trim().to_lowercase()
}

/// One session as the system reports it, for diagnostics and for choosing
/// between several players.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionInfo {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    /// The genres field, where some bridges publish a track id.
    pub genres: Vec<String>,
}

/// Something the host has to react to.
/// Something the host has to react to.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// New track, or the same track with changed metadata.
    Session(MediaInfo),
    /// A fresh timeline report. Apply with `MediaClock::observe_age`.
    Position {
        position_ms: i64,
        /// `TimelineProperties.LastUpdatedTime` as a Windows filetime.
        updated_filetime: i64,
        playing: bool,
        rate: f64,
    },
    /// Album art for `id`, fetched once per track.
    Artwork {
        /// Title and artist the image belongs to.
        id: String,
        bytes: Vec<u8>,
    },
    /// No session is active any more.
    Closed,
    /// The watcher hit an error but is still running.
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmtcError {
    /// The session manager could not be created.
    Manager(String),
    /// This build is not running on Windows.
    Unsupported,
    /// The watcher thread could not be spawned.
    Thread(String),
}

impl fmt::Display for SmtcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SmtcError::Manager(m) => write!(f, "session manager unavailable: {m}"),
            SmtcError::Unsupported => write!(f, "SMTC is only available on Windows"),
            SmtcError::Thread(m) => write!(f, "could not start watcher thread: {m}"),
        }
    }
}

impl std::error::Error for SmtcError {}

/// Current time as a Windows filetime (100 ns since 1601-01-01).
pub fn filetime_now() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => EPOCH_DIFFERENCE_100NS + (d.as_nanos() / 100) as i64,
        Err(_) => EPOCH_DIFFERENCE_100NS,
    }
}

/// Age of a report in microseconds, clamped to `0..=MAX_AGE_US`.
///
/// A filetime of zero means the player never set `LastUpdatedTime`; such a
/// report is treated as fresh rather than two thousand years old.
pub fn age_us_from(updated_filetime: i64, now_filetime: i64) -> i64 {
    if updated_filetime <= 0 {
        return 0;
    }
    let delta_100ns = now_filetime.saturating_sub(updated_filetime);
    if delta_100ns <= 0 {
        return 0;
    }
    ((delta_100ns / 10).min(MAX_AGE_US)).max(0)
}

/// Convert a `TimeSpan` (100 ns units) to milliseconds.
pub fn timespan_ms(duration_100ns: i64) -> i64 {
    duration_100ns / 10_000
}

/// Map a `GlobalSystemMediaTransportControlsSessionPlaybackStatus` value.
///
/// 0 Closed, 1 Opened, 2 Changing, 3 Stopped, 4 Playing, 5 Paused.
pub fn status_playing(status: i32) -> Option<bool> {
    match status {
        4 => Some(true),
        3 | 5 => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_report_has_no_age() {
        let now = filetime_now();
        assert_eq!(age_us_from(now, now), 0);
    }

    #[test]
    fn age_is_derived_from_the_filetime_delta() {
        let now = 100 * 10_000_000i64; // arbitrary base
        assert_eq!(age_us_from(now - 5_000, now), 500); // 5000 * 100ns = 500us
    }

    #[test]
    fn age_is_clamped() {
        let now = 10 * 10_000_000i64;
        assert_eq!(age_us_from(1, now), MAX_AGE_US);
    }

    #[test]
    fn future_timestamps_report_zero_age() {
        let now = 10 * 10_000_000i64;
        assert_eq!(age_us_from(now + 10_000, now), 0);
    }

    #[test]
    fn unset_timestamp_is_treated_as_fresh() {
        assert_eq!(age_us_from(0, filetime_now()), 0);
    }

    #[test]
    fn timespan_conversion() {
        assert_eq!(timespan_ms(10_000), 1);
        assert_eq!(timespan_ms(0), 0);
        assert_eq!(timespan_ms(2_145_000_000), 214_500);
    }

    #[test]
    fn playback_status_mapping() {
        assert_eq!(status_playing(4), Some(true));
        assert_eq!(status_playing(5), Some(false));
        assert_eq!(status_playing(3), Some(false));
        assert_eq!(status_playing(1), None);
    }

    #[test]
    fn key_ignores_album_and_case() {
        let a = MediaInfo {
            title: "Song ".into(),
            artist: "A".into(),
            album: "X".into(),
            duration_ms: Some(1000),
            ..Default::default()
        };
        let b = MediaInfo {
            title: "song".into(),
            artist: "a ".into(),
            album: "Y".into(),
            duration_ms: Some(1000),
            ..Default::default()
        };
        assert_eq!(a.key(), b.key());
    }
}
