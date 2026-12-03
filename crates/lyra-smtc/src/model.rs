//! Platform-independent pieces: event types, and the filetime arithmetic that
//! turns `TimelineProperties.LastUpdatedTime` into an age in microseconds and
//! decides when that age can be trusted.

use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 100 ns intervals between 1601-01-01 and 1970-01-01.
const EPOCH_DIFFERENCE_100NS: i64 = 116_444_736_000_000_000;

/// Reports older than this are treated as this old.
///
/// An age of minutes is normal: many players publish a position when a track
/// starts and then say nothing until the next pause or seek. [`Playhead`] has
/// already set aside the stamps that cannot be counting playback, so this bound
/// only stops a system clock that jumped from producing nonsense.
pub const MAX_AGE_US: i64 = 24 * 60 * 60 * 1_000_000;

/// How long the cover of the song before may stay after a track change.
///
/// A player may publish the picture a moment after the title, and the watcher
/// looks once a second. Dropping the old one sooner than its next look would
/// flash the background at every track change.
pub const COVER_WAIT: Duration = Duration::from_millis(1500);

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
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// New track, or the same track with changed metadata.
    Session(MediaInfo),
    /// A fresh timeline report. Apply with `MediaClock::observe_age`.
    Position {
        position_ms: i64,
        /// When `position_ms` was right, as a Windows filetime. This is the
        /// player's own `LastUpdatedTime` unless [`Playhead`] knows better.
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

/// One read of a session's timeline and playback state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionTimeline {
    pub position_ms: i64,
    /// `TimelineProperties.LastUpdatedTime`, or zero when it was never set.
    pub updated_filetime: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub playing: bool,
    pub rate: f64,
}

/// A position, and the filetime at which it was right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anchor {
    pub position_ms: i64,
    pub filetime: i64,
}

impl SessionTimeline {
    /// Whether the player publishes a timeline at all. NetEase and KuGou claim to be
    /// playing and leave everything at zero.
    pub fn has_length(&self) -> bool {
        self.end_ms > self.start_ms
    }

    /// Where the player is now, going by this read alone.
    pub fn position_at(&self, now_filetime: i64) -> i64 {
        self.advance(self.anchor(now_filetime), now_filetime)
    }

    /// What the player last published, stamped with when it was right.
    ///
    /// A stamp that is missing, in the future, or so old that the track would be
    /// over cannot be counting playback. The position is then taken as current.
    fn anchor(&self, now_filetime: i64) -> Anchor {
        let published = Anchor {
            position_ms: self.position_ms,
            filetime: self.updated_filetime,
        };
        let stamped = published.filetime > 0 && published.filetime <= now_filetime;
        if stamped && self.elapsed_position(published, now_filetime) <= self.end_ms {
            return published;
        }
        Anchor {
            filetime: now_filetime,
            ..published
        }
    }

    /// Move an anchor's position on to `now_filetime`, but not past the end.
    pub(crate) fn advance(&self, anchor: Anchor, now_filetime: i64) -> i64 {
        self.elapsed_position(anchor, now_filetime)
            .min(self.end_ms.max(anchor.position_ms))
    }

    fn elapsed_position(&self, anchor: Anchor, now_filetime: i64) -> i64 {
        if !self.playing {
            return anchor.position_ms;
        }
        let elapsed_ms = now_filetime.saturating_sub(anchor.filetime).max(0) as f64 / 10_000.0;
        anchor
            .position_ms
            .saturating_add((elapsed_ms * self.rate) as i64)
    }
}

/// Works out when a session's position was right.
///
/// Windows stamps a position when the player publishes it, so `position + time
/// since the stamp` is where playback is now, even minutes later. It stops being
/// true once the player pauses, resumes or changes speed without publishing
/// again: the time since the stamp then includes time that was not played. This
/// watches for those moments and moves the anchor to them.
#[derive(Debug, Default)]
pub struct Playhead {
    last: Option<Seen>,
    /// How often the player stamped a position of zero again during this song.
    zeros: u32,
    stuck: bool,
}

/// The last read of a timeline.
#[derive(Debug, Clone, Copy)]
struct Seen {
    read: SessionTimeline,
    anchor: Anchor,
    /// When the player's report was seen first.
    since: i64,
}

impl Seen {
    /// Whether the player has published nothing since.
    fn is_report_of(&self, read: &SessionTimeline) -> bool {
        (self.read.position_ms, self.read.updated_filetime)
            == (read.position_ms, read.updated_filetime)
    }
}

/// A player publishes the title and the timeline of a song moments apart, in either
/// order. A report that is older than this when the title comes belongs to the song
/// before: three seconds.
const SAME_SONG_100NS: i64 = 30_000_000;

/// A read this far from where playback should be is a seek or another song.
const JUMP_MS: i64 = 1_000;

impl Playhead {
    /// Take one read of the timeline. The answer only changes when the player
    /// publishes something or its playback state changes.
    pub fn observe(&mut self, read: SessionTimeline, now_filetime: i64) -> Anchor {
        let (anchor, since) = match self.last {
            Some(last) if last.is_report_of(&read) => {
                let before = last.read;
                let anchor = if (before.playing, before.rate) == (read.playing, read.rate) {
                    last.anchor
                } else {
                    Anchor {
                        position_ms: before.advance(last.anchor, now_filetime),
                        filetime: now_filetime,
                    }
                };
                (anchor, last.since)
            }
            last => {
                self.count_zeros(last, &read);
                (read.anchor(now_filetime), now_filetime)
            }
        };
        self.last = Some(Seen {
            read,
            anchor,
            since,
        });
        anchor
    }

    /// [`observe`](Self::observe) for a read that came with the title of another
    /// song. A report from the song before says nothing about this one, which then
    /// starts now.
    pub fn next_song(&mut self, read: SessionTimeline, now_filetime: i64) -> Anchor {
        let anchor = self.observe(read, now_filetime);
        self.zeros = 0;
        match &mut self.last {
            Some(last) if now_filetime - last.since > SAME_SONG_100NS => {
                last.anchor = Anchor {
                    position_ms: 0,
                    filetime: now_filetime,
                };
                last.anchor
            }
            _ => anchor,
        }
    }

    /// Whether `read` is more than the song playing on: a seek, a new start, another
    /// length.
    pub fn jumps(&self, read: &SessionTimeline, now_filetime: i64) -> bool {
        let Some(last) = &self.last else {
            return true;
        };
        if last.read.end_ms != read.end_ms {
            return true;
        }
        let expected_ms = last.read.advance(last.anchor, now_filetime);
        let published_ms = read.position_at(now_filetime);
        !last.is_report_of(read) && (published_ms - expected_ms).abs() > JUMP_MS
    }

    /// Whether the player has stamped a position of zero again since the song began.
    /// Going back to the start does that once, so it may mean nothing yet.
    pub fn repeats_zero(&self) -> bool {
        self.zeros > 0
    }

    /// Whether the player keeps stamping a position of zero while it plays. Such a
    /// timeline has a length and no playhead. It stays in mind from song to song,
    /// until the player publishes a position after all.
    pub fn is_stuck(&self) -> bool {
        self.stuck
    }

    fn count_zeros(&mut self, last: Option<Seen>, read: &SessionTimeline) {
        if read.position_ms > 0 {
            self.zeros = 0;
            self.stuck = false;
        } else if last.map_or(false, |last| {
            last.read.position_ms == 0 && last.read.playing && read.playing
        }) {
            self.zeros += 1;
            self.stuck |= self.zeros >= 3;
        }
    }
}

/// Convert a `TimeSpan` (100 ns units) to milliseconds.
pub fn timespan_ms(duration_100ns: i64) -> i64 {
    duration_100ns / 10_000
}

/// Convert milliseconds to the 100 ns units of a `TimeSpan`, which Windows also
/// calls ticks.
pub fn timespan_100ns(ms: i64) -> i64 {
    ms.saturating_mul(10_000)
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
        let hour = 60 * 60 * SECOND;
        let now = 1_000 * hour;
        assert_eq!(age_us_from(now - hour, now), 60 * 60 * 1_000_000);
        assert_eq!(age_us_from(1, now), MAX_AGE_US);
    }

    /// One second in filetime units.
    const SECOND: i64 = 10_000_000;
    const NOW: i64 = 1_000_000 * SECOND;

    /// A four minute track at `position_ms`, stamped `age_s` seconds before `NOW`.
    fn read(position_ms: i64, age_s: i64, playing: bool) -> SessionTimeline {
        SessionTimeline {
            position_ms,
            updated_filetime: NOW - age_s * SECOND,
            start_ms: 0,
            end_ms: 240_000,
            playing,
            rate: 1.0,
        }
    }

    /// Where a clock that is fed the anchor ends up at `now`.
    fn clock_position(anchor: Anchor, playing: bool, rate: f64, now: i64) -> i64 {
        let clock = lyra_clock::MediaClock::with_source(Box::new(
            lyra_clock::ManualTimeSource::new(1_000_000),
        ));
        let age_us = age_us_from(anchor.filetime, now);
        clock.observe_age(anchor.position_ms, age_us, playing, rate);
        clock.raw_position_ms()
    }

    #[test]
    fn starting_in_the_middle_of_a_song_catches_up() {
        // The player spoke once, five seconds in, a minute ago.
        let anchor = Playhead::default().observe(read(5_000, 60, true), NOW);
        assert_eq!(clock_position(anchor, true, 1.0, NOW), 65_000);

        // Paused time is not playback, however long ago the stamp is.
        let anchor = Playhead::default().observe(read(5_000, 60, false), NOW);
        assert_eq!(clock_position(anchor, false, 1.0, NOW), 5_000);
    }

    #[test]
    fn a_quiet_player_keeps_one_anchor() {
        let mut playhead = Playhead::default();
        let first = playhead.observe(read(5_000, 0, true), NOW);
        for second in 1..60 {
            let later = playhead.observe(read(5_000, 0, true), NOW + second * SECOND);
            assert_eq!(later, first, "nothing new to report");
        }
    }

    #[test]
    fn a_pause_the_player_did_not_stamp_is_not_played() {
        let mut playhead = Playhead::default();
        playhead.observe(read(5_000, 0, true), NOW);

        // Ten seconds in it pauses, and the old stamp stays.
        let paused_at = NOW + 10 * SECOND;
        let paused = playhead.observe(read(5_000, 0, false), paused_at);
        assert_eq!(clock_position(paused, false, 1.0, paused_at), 15_000);

        // Five minutes later it resumes.
        let resumed_at = paused_at + 300 * SECOND;
        let resumed = playhead.observe(read(5_000, 0, true), resumed_at);
        let now = resumed_at + 3 * SECOND;
        assert_eq!(clock_position(resumed, true, 1.0, now), 18_000);
    }

    #[test]
    fn a_speed_change_the_player_did_not_stamp_counts_from_then_on() {
        let mut playhead = Playhead::default();
        playhead.observe(read(0, 0, true), NOW);
        let faster = SessionTimeline {
            rate: 2.0,
            ..read(0, 0, true)
        };
        let changed_at = NOW + 10 * SECOND;
        let anchor = playhead.observe(faster, changed_at);
        let now = changed_at + 5 * SECOND;
        assert_eq!(clock_position(anchor, true, 2.0, now), 20_000);
    }

    #[test]
    fn what_the_player_publishes_wins_over_the_estimate() {
        let mut playhead = Playhead::default();
        playhead.observe(read(5_000, 0, true), NOW);
        playhead.observe(read(5_000, 0, false), NOW + 10 * SECOND);
        // The stamp for the pause arrives one poll late.
        let late = SessionTimeline {
            updated_filetime: NOW + 10 * SECOND,
            ..read(14_900, 0, false)
        };
        let anchor = playhead.observe(late, NOW + 11 * SECOND);
        assert_eq!(anchor.position_ms, 14_900);
        assert_eq!(anchor.filetime, NOW + 10 * SECOND);
    }

    #[test]
    fn a_stamp_that_cannot_be_playback_is_set_aside() {
        // An hour of a four minute track: the stamp covers a long pause.
        let stale = Playhead::default().observe(read(5_000, 3_600, true), NOW);
        assert_eq!(clock_position(stale, true, 1.0, NOW), 5_000);

        let unset = SessionTimeline {
            updated_filetime: 0,
            ..read(5_000, 0, true)
        };
        let mut playhead = Playhead::default();
        let anchor = playhead.observe(unset, NOW);
        assert_eq!(clock_position(anchor, true, 1.0, NOW), 5_000);
        // Once seen, the position has an age like any other.
        let later = NOW + 30 * SECOND;
        let anchor = playhead.observe(unset, later);
        assert_eq!(clock_position(anchor, true, 1.0, later), 35_000);

        // One from the future would hold the song back until then.
        let anchor = Playhead::default().observe(read(5_000, -30, true), NOW);
        assert_eq!(clock_position(anchor, true, 1.0, NOW), 5_000);
        assert_eq!(clock_position(anchor, true, 1.0, later), 35_000);
    }

    #[test]
    fn a_position_never_runs_past_the_end() {
        let mut playhead = Playhead::default();
        playhead.observe(read(239_000, 0, true), NOW);
        let paused = playhead.observe(read(239_000, 0, false), NOW + 60 * SECOND);
        assert_eq!(paused.position_ms, 240_000);
        assert_eq!(read(0, 60, true).position_at(NOW), 60_000);
        assert_eq!(read(0, 3_600, true).position_at(NOW), 0);
        let faster = SessionTimeline {
            rate: 1.5,
            ..read(10_000, 60, true)
        };
        assert_eq!(faster.position_at(NOW), 100_000);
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
        assert_eq!(timespan_100ns(214_500), 2_145_000_000);
        assert_eq!(timespan_100ns(i64::MAX), i64::MAX);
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
