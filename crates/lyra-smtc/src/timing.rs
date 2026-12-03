//! Which clock a session is followed by: the timeline its player publishes, the
//! playhead in the player's memory, or the wall clock.

use std::time::{Duration, Instant};

use crate::model::{Anchor, Playhead, SessionTimeline};

/// Works out where a song is from what its player lets out.
#[derive(Debug, Default)]
pub(crate) struct Timing {
    playhead: Playhead,
    /// Stands in for a player that publishes no position.
    free_run: FreeRun,
    estimating: bool,
}

impl Timing {
    /// Whether this read is more than the song playing on. Another title may come
    /// with it then.
    pub(crate) fn jumps(&self, read: &SessionTimeline, now_filetime: i64) -> bool {
        read.has_length() && self.playhead.jumps(read, now_filetime)
    }

    /// Whether the wall clock is all there is for a song that plays. It counts from
    /// the moment the title was seen, so that moment had better be right.
    pub(crate) fn estimates(&self) -> bool {
        self.estimating
    }

    /// Where the song is, and when that was right.
    ///
    /// `new_song` says that the title is another one than at the read before, and
    /// `memory` looks into the player's process for a position in milliseconds. It
    /// is only asked when the player publishes none.
    pub(crate) fn observe(
        &mut self,
        read: SessionTimeline,
        new_song: bool,
        memory: impl FnOnce() -> Option<i64>,
        now_filetime: i64,
        now: Instant,
    ) -> Anchor {
        if new_song {
            self.free_run = FreeRun::default();
        }
        self.estimating = false;
        if read.has_length() {
            let anchor = if new_song {
                self.playhead.next_song(read, now_filetime)
            } else {
                self.playhead.observe(read, now_filetime)
            };
            if !self.playhead.is_stuck() {
                // The wall clock goes on from here, should the timeline go away. It
                // must not follow a zero that is only published over and over.
                let position_ms = read.advance(anchor, now_filetime);
                if self.playhead.repeats_zero() {
                    self.free_run.observe(read.playing, now);
                } else {
                    self.free_run.follow(position_ms, read.playing, now);
                }
                return anchor;
            }
        }
        // Sessions that never report a timeline (NetEase and KuGou among them) claim
        // to be playing while the position stays at zero. Without a fallback the
        // overlay would sit on the first line forever.
        let position_ms = match memory() {
            Some(position_ms) => {
                self.free_run.follow(position_ms, read.playing, now);
                position_ms
            }
            None => {
                self.estimating = read.playing;
                self.free_run.observe(read.playing, now)
            }
        };
        Anchor {
            position_ms,
            filetime: now_filetime,
        }
    }
}

/// Position for a session that never reports one.
///
/// The wall clock stands in, but a pause must not rewind it: the base position is
/// carried across a stop and only starts over with another song.
#[derive(Debug, Default)]
struct FreeRun {
    /// Position the current run started from.
    base_ms: i64,
    /// When the run started; `None` while paused or before the first tick.
    started: Option<Instant>,
}

impl FreeRun {
    /// Run on from a position that is known.
    fn follow(&mut self, position_ms: i64, playing: bool, now: Instant) {
        self.base_ms = position_ms;
        self.started = playing.then_some(now);
    }

    /// The position now, advancing only while playing.
    fn observe(&mut self, playing: bool, now: Instant) -> i64 {
        let run = self.started.map_or(Duration::ZERO, |started| {
            now.saturating_duration_since(started)
        });
        self.follow(self.base_ms + run.as_millis() as i64, playing, now);
        self.base_ms
    }
}

/// When to try something again that keeps failing.
#[derive(Debug, Default)]
pub(crate) struct Backoff {
    next: Option<Instant>,
    failures: u32,
}

impl Backoff {
    /// The wait after the first failure. It doubles with every further one.
    const FIRST: Duration = Duration::from_secs(5);
    /// Five seconds, doubled this often, are five minutes.
    const DOUBLINGS: u32 = 6;

    pub(crate) fn is_due(&self, now: Instant) -> bool {
        self.next.map_or(true, |next| now >= next)
    }

    pub(crate) fn failed(&mut self, now: Instant) {
        self.next = Some(now + Self::FIRST * 2u32.pow(self.failures.min(Self::DOUBLINGS)));
        self.failures += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One second in filetime units.
    const SECOND: i64 = 10_000_000;
    const NOW: i64 = 1_000_000 * SECOND;

    /// A player and the watcher that polls it.
    struct Session {
        timing: Timing,
        read: SessionTimeline,
        memory: Option<i64>,
        started: Instant,
        at_ms: i64,
    }

    impl Session {
        /// A song of four minutes that has been playing for `age_s` seconds, going by
        /// the only stamp the player has set so far.
        fn new(age_s: i64) -> Self {
            Self {
                timing: Timing::default(),
                read: SessionTimeline {
                    position_ms: 0,
                    updated_filetime: NOW - age_s * SECOND,
                    start_ms: 0,
                    end_ms: 240_000,
                    playing: true,
                    rate: 1.0,
                },
                memory: None,
                started: Instant::now(),
                at_ms: 0,
            }
        }

        /// One whose player lets nothing out.
        fn silent() -> Self {
            let mut session = Self::new(0);
            session.read.updated_filetime = 0;
            session.read.end_ms = 0;
            session
        }

        fn now(&self) -> i64 {
            NOW + self.at_ms * 10_000
        }

        fn publish(&mut self, position_ms: i64) {
            self.read.position_ms = position_ms;
            self.read.updated_filetime = self.now();
        }

        /// Poll, and return where a host that applies the answer ends up.
        fn poll(&mut self, new_song: bool) -> i64 {
            let now = self.started + Duration::from_millis(self.at_ms as u64);
            let (memory, filetime) = (self.memory, self.now());
            let timing = &mut self.timing;
            let anchor = timing.observe(self.read, new_song, || memory, filetime, now);
            self.read.advance(anchor, filetime)
        }

        /// Poll five times a second for `ms`, and return the last position.
        fn run(&mut self, ms: i64) -> i64 {
            let end = self.at_ms + ms;
            let mut position_ms = 0;
            while self.at_ms < end {
                self.at_ms += 200;
                position_ms = self.poll(false);
            }
            position_ms
        }
    }

    #[test]
    fn a_song_that_was_stamped_at_its_start_is_followed_from_there() {
        // The watcher starts a minute into the song, and the player is silent since.
        let mut session = Session::new(60);
        assert_eq!(session.poll(true), 60_000);
        assert_eq!(session.run(30_000), 90_000);
        // The next song is noticed a second after its stamp.
        session.publish(0);
        session.at_ms += 1_000;
        assert_eq!(session.poll(true), 1_000);
        assert_eq!(session.run(30_000), 31_000);
        // Back to its start.
        session.publish(0);
        assert_eq!(session.run(2_000), 2_000);
        assert!(!session.timing.estimates());
    }

    #[test]
    fn a_report_for_the_song_before_is_not_the_next_songs() {
        let mut session = Session::new(0);
        session.poll(true);
        assert_eq!(session.run(60_000), 60_000);
        // The title changes, and the timeline does not.
        assert_eq!(session.poll(true), 0);
        assert_eq!(session.run(10_000), 10_000);
        // A player that sets no stamps at all.
        session.read.updated_filetime = 0;
        session.run(60_000);
        assert_eq!(session.poll(true), 0);
        assert_eq!(session.run(10_000), 10_000);
    }

    #[test]
    fn a_player_that_only_stamps_zero_runs_on_the_wall_clock() {
        let mut session = Session::new(0);
        session.poll(true);
        for _ in 0..4 {
            session.run(5_000);
            session.publish(0);
        }
        assert_eq!(session.run(5_000), 25_000, "since the song began");
        // It is known for that when the next song comes.
        session.publish(0);
        session.poll(true);
        session.run(5_000);
        session.publish(0);
        assert_eq!(session.run(5_000), 10_000);
        // Until it has a position after all.
        session.publish(42_000);
        assert_eq!(session.run(1_000), 43_000);
        session.read = Session::silent().read;
        assert_eq!(session.run(1_000), 44_000, "and it goes on from there");
    }

    #[test]
    fn a_pause_does_not_count_before_the_zeros_are_known_for_what_they_are() {
        let mut session = Session::new(0);
        session.poll(true);
        for _ in 0..2 {
            session.run(5_000);
            session.publish(0);
        }
        session.poll(false);
        session.read.playing = false;
        session.run(60_000);
        session.read.playing = true;
        for _ in 0..3 {
            session.poll(false);
            session.run(5_000);
            session.publish(0);
        }
        // The pause was noticed at the first poll after it, a fifth of a second in.
        assert_eq!(session.run(5_000), 30_200);
        assert!(session.timing.estimates());
    }

    #[test]
    fn a_song_that_waits_at_its_start_is_not_stuck() {
        let mut session = Session::new(0);
        session.read.playing = false;
        session.poll(true);
        for _ in 0..8 {
            session.run(1_000);
            session.publish(0);
        }
        session.read.playing = true;
        session.publish(0);
        assert_eq!(session.run(5_000), 5_000);
        assert!(
            !session.timing.estimates(),
            "its timeline is as good as any"
        );
    }

    #[test]
    fn songs_that_are_stamped_only_at_their_start_are_not_stuck() {
        let mut session = Session::new(0);
        session.poll(true);
        for _ in 0..8 {
            session.run(20_000);
            session.publish(0);
            assert_eq!(session.poll(true), 0);
        }
        assert_eq!(session.run(20_000), 20_000);
        assert!(!session.timing.estimates());
    }

    #[test]
    fn a_silent_player_runs_on_the_wall_clock_from_song_to_song() {
        let mut session = Session::silent();
        session.poll(true);
        assert_eq!(session.run(3_000), 3_000);
        assert!(session.timing.estimates());
        // Paused time does not count.
        session.read.playing = false;
        assert_eq!(session.run(30_000), 3_200);
        assert!(!session.timing.estimates());
        session.read.playing = true;
        session.poll(false);
        assert_eq!(session.run(2_000), 5_200);
        assert_eq!(session.poll(true), 0, "another song");
        assert_eq!(session.run(2_000), 2_000);
        // It has a timeline after all.
        session.read = Session::new(0).read;
        session.publish(50_000);
        assert_eq!(session.run(2_000), 52_000);
        assert!(!session.timing.estimates());
    }

    #[test]
    fn the_wall_clock_goes_on_from_the_last_position_that_was_known() {
        // From the player's memory, which is read again after a moment.
        let mut session = Session::silent();
        session.memory = Some(60_000);
        assert_eq!(session.poll(true), 60_000);
        assert!(!session.timing.estimates());
        session.memory = None;
        assert_eq!(session.run(5_000), 65_000);
        // From a timeline that went away.
        let mut session = Session::new(0);
        session.publish(100_000);
        session.poll(true);
        session.run(5_000);
        session.read = Session::silent().read;
        assert_eq!(session.run(5_000), 110_000);
        // And from its start, when somebody went back there before.
        let mut session = Session::new(0);
        session.publish(100_000);
        session.poll(true);
        session.run(5_000);
        session.publish(0);
        session.run(5_000);
        session.read = Session::silent().read;
        assert_eq!(session.run(5_000), 10_000);
    }

    #[test]
    fn only_a_jump_is_worth_asking_for_the_title() {
        let mut session = Session::new(0);
        let jumps = |session: &Session| session.timing.jumps(&session.read, session.now());
        assert!(jumps(&session), "nothing is known yet");
        session.poll(true);
        session.run(10_000);
        assert!(!jumps(&session));
        session.publish(10_100);
        assert!(!jumps(&session), "playing on");
        session.poll(false);
        // A pause the player does not stamp moves the anchor, which is no jump.
        session.read.playing = false;
        session.run(30_000);
        session.read.playing = true;
        session.run(1_000);
        assert!(!jumps(&session));
        session.publish(0);
        assert!(jumps(&session), "a new start");
        session.poll(false);
        session.read.end_ms = 180_000;
        assert!(jumps(&session), "another length");
        assert!(!jumps(&Session::silent()), "there is no timeline to jump");
    }

    #[test]
    fn the_waits_after_failures_grow_and_end_at_five_minutes() {
        let start = Instant::now();
        let mut backoff = Backoff::default();
        assert!(backoff.is_due(start));
        for wait_s in [5, 10, 20, 40, 80, 160, 320, 320, 320] {
            backoff.failed(start);
            let wait = Duration::from_secs(wait_s);
            assert!(!backoff.is_due(start + wait - Duration::from_millis(1)));
            assert!(backoff.is_due(start + wait));
        }
    }
}
