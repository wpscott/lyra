//! Media clock driven by coarse, event-based position reports.
//!
//! System media sessions report a position together with the wall-clock instant
//! at which that position was valid, and then stay quiet for anywhere between a
//! few hundred milliseconds and several seconds. Reading the reported position
//! directly therefore produces a stuttering karaoke wipe; extrapolating without
//! correction accumulates drift.
//!
//! This clock does both, and adds a slew term so corrections never jump:
//!
//! ```text
//! position(t) = anchor_pos + (t - anchor_wall) * rate + correction(t)
//! correction(t) = corr_us * (1 - clamp((t - corr_set) / SLEW, 0, 1))
//! ```
//!
//! When a sample arrives, the clock anchors on it and keeps the difference to
//! what it was showing as `correction`, so the displayed position is continuous
//! at the sample instant and converges to the reported timeline over `SLEW`. A
//! sample that arrives before then starts a new window with whatever is left, so
//! frequent reports settle more gently but never swing past the timeline. A
//! discontinuity larger than `SEEK_THRESHOLD` is treated as a seek and applied
//! immediately.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// How long a correction takes to be absorbed, in microseconds.
pub const SLEW_US: f64 = 1_500_000.0;

/// Errors above this magnitude are treated as seeks rather than drift.
pub const SEEK_THRESHOLD_MS: i64 = 400;

/// A monotonic time source, in microseconds.
pub trait TimeSource: Send + Sync {
    fn now_us(&self) -> i64;
}

/// Wall clock backed by the monotonic system timer.
#[derive(Debug)]
pub struct SystemTimeSource {
    origin: Instant,
}

impl SystemTimeSource {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemTimeSource {
    fn default() -> Self {
        Self::new()
    }
}

impl TimeSource for SystemTimeSource {
    fn now_us(&self) -> i64 {
        self.origin.elapsed().as_micros() as i64
    }
}

/// Manually advanced time source, for tests and for synthetic playback.
#[derive(Debug, Default, Clone)]
pub struct ManualTimeSource {
    now_us: Arc<AtomicI64>,
}

impl ManualTimeSource {
    pub fn new(start_us: i64) -> Self {
        Self {
            now_us: Arc::new(AtomicI64::new(start_us)),
        }
    }

    pub fn set(&self, us: i64) {
        self.now_us.store(us, Ordering::SeqCst);
    }

    pub fn advance_ms(&self, ms: i64) {
        self.now_us.fetch_add(ms * 1000, Ordering::SeqCst);
    }
}

impl TimeSource for ManualTimeSource {
    fn now_us(&self) -> i64 {
        self.now_us.load(Ordering::SeqCst)
    }
}

/// A position report from a media session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// Position of the playhead when the report was produced, in milliseconds.
    pub position_ms: i64,
    /// Monotonic instant at which `position_ms` was valid, in microseconds.
    pub reported_at_us: i64,
    /// Whether the session was playing when the report was produced.
    pub playing: bool,
    /// Playback rate, `1.0` for normal speed.
    pub rate: f64,
}

impl Sample {
    pub fn playing(position_ms: i64, reported_at_us: i64) -> Self {
        Self {
            position_ms,
            reported_at_us,
            playing: true,
            rate: 1.0,
        }
    }

    pub fn paused(position_ms: i64, reported_at_us: i64) -> Self {
        Self {
            position_ms,
            reported_at_us,
            playing: false,
            rate: 0.0,
        }
    }
}

/// What the clock did with a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observed {
    /// No sample had been seen before; the clock anchored to it.
    Initialized,
    /// Playback is paused; the clock froze at the reported position.
    Frozen,
    /// Playback resumed after a pause; the anchor moved to the resume instant.
    Resumed { err_ms: i64 },
    /// Small error, absorbed by the slew term.
    Adjusted { err_ms: i64 },
    /// Large error, applied immediately as a seek.
    Resynced { err_ms: i64 },
}

/// A read-only view of the clock, useful for diagnostics and event payloads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapshot {
    pub position_ms: i64,
    pub playing: bool,
    pub rate: f64,
    pub user_offset_ms: i64,
    pub samples: u64,
    pub resyncs: u64,
}

#[derive(Debug)]
struct Inner {
    ready: bool,
    playing: bool,
    rate: f64,
    base_pos_us: i64,
    base_wall_us: i64,
    corr_us: f64,
    corr_set_us: i64,
    user_offset_us: i64,
    samples: u64,
    resyncs: u64,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            ready: false,
            playing: false,
            rate: 0.0,
            base_pos_us: 0,
            base_wall_us: 0,
            corr_us: 0.0,
            corr_set_us: 0,
            user_offset_us: 0,
            samples: 0,
            resyncs: 0,
        }
    }
}

fn fade(wall_us: i64, corr_set_us: i64) -> f64 {
    let dt = (wall_us - corr_set_us) as f64;
    if dt <= 0.0 {
        1.0
    } else {
        (1.0 - dt / SLEW_US).clamp(0.0, 1.0)
    }
}

/// The media clock.
pub struct MediaClock {
    inner: Mutex<Inner>,
    time: Box<dyn TimeSource>,
}

impl MediaClock {
    pub fn new() -> Self {
        Self::with_source(Box::new(SystemTimeSource::new()))
    }

    pub fn with_source(time: Box<dyn TimeSource>) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            time,
        }
    }

    /// True once at least one sample has been applied.
    pub fn is_ready(&self) -> bool {
        self.lock().ready
    }

    pub fn is_playing(&self) -> bool {
        let inner = self.lock();
        inner.ready && inner.playing
    }

    /// Position in milliseconds, including the user offset.
    pub fn position_ms(&self) -> i64 {
        let wall = self.time.now_us();
        let inner = self.lock();
        if !inner.ready {
            return inner.user_offset_us / 1000;
        }
        (self.raw_us(&inner, wall) + inner.user_offset_us) / 1000
    }

    /// Position in milliseconds without the user offset applied.
    pub fn raw_position_ms(&self) -> i64 {
        let wall = self.time.now_us();
        let inner = self.lock();
        if !inner.ready {
            return 0;
        }
        self.raw_us(&inner, wall) / 1000
    }

    fn raw_us(&self, inner: &Inner, wall_us: i64) -> i64 {
        let dt = (wall_us - inner.base_wall_us) as f64;
        let raw = inner.base_pos_us as f64 + dt * inner.rate;
        let corr = inner.corr_us * fade(wall_us, inner.corr_set_us);
        (raw + corr).round() as i64
    }

    /// Feed a position report from the media session.
    pub fn observe(&self, sample: Sample) -> Observed {
        let wall = self.time.now_us();
        let mut inner = self.lock();
        inner.samples += 1;

        if !sample.playing {
            inner.ready = true;
            inner.playing = false;
            inner.rate = 0.0;
            inner.base_pos_us = sample.position_ms * 1000;
            inner.base_wall_us = wall;
            inner.corr_us = 0.0;
            inner.corr_set_us = wall;
            return Observed::Frozen;
        }

        let rate = if sample.rate.is_finite() && sample.rate > 0.0 {
            sample.rate
        } else {
            1.0
        };
        let reported = if sample.reported_at_us <= 0 {
            wall
        } else {
            sample.reported_at_us
        };
        // Where the player should be right now, if it kept running.
        let expected_us =
            sample.position_ms * 1000 + ((wall - reported) as f64 * rate).round() as i64;

        if !inner.ready {
            inner.ready = true;
            inner.playing = true;
            inner.rate = rate;
            inner.base_pos_us = expected_us;
            inner.base_wall_us = wall;
            inner.corr_us = 0.0;
            inner.corr_set_us = wall;
            return Observed::Initialized;
        }

        let actual_us = self.raw_us(&inner, wall);
        let err_ms = (expected_us - actual_us) / 1000;

        // Resuming after a pause: the paused interval must not be counted as
        // playback, so re-anchor at the current instant instead of letting the
        // time since the pause accumulate into the position.
        if !inner.playing {
            inner.playing = true;
            inner.rate = rate;
            inner.base_pos_us = expected_us;
            inner.base_wall_us = wall;
            inner.corr_us = 0.0;
            inner.corr_set_us = wall;
            if err_ms.abs() > SEEK_THRESHOLD_MS {
                inner.resyncs += 1;
                return Observed::Resynced { err_ms };
            }
            return Observed::Resumed { err_ms };
        }

        if err_ms.abs() > SEEK_THRESHOLD_MS {
            inner.playing = true;
            inner.rate = rate;
            inner.base_pos_us = expected_us;
            inner.base_wall_us = wall;
            inner.corr_us = 0.0;
            inner.corr_set_us = wall;
            inner.resyncs += 1;
            return Observed::Resynced { err_ms };
        }

        // Keep the displayed position continuous: anchor on the report and carry
        // the difference to what was on screen as the correction, which then
        // decays to zero. Moving the old anchor by the error instead would count
        // what is left of the previous correction twice, and swing past the
        // player. Anchoring here also starts a new segment, so a new rate never
        // rewrites the time already elapsed at the old one.
        inner.base_pos_us = expected_us;
        inner.base_wall_us = wall;
        inner.rate = rate;
        inner.playing = true;
        inner.corr_us = (actual_us - expected_us) as f64;
        inner.corr_set_us = wall;
        Observed::Adjusted { err_ms }
    }

    /// Feed a report that carries its own age rather than a local timestamp.
    ///
    /// System media sessions report a position together with the instant it was
    /// valid, on a different clock than this one. The caller measures the age and
    /// this method projects the position forward by that much.
    ///
    /// Projecting here rather than backdating a timestamp matters: the age can
    /// exceed this clock's own uptime (a report produced before the clock was
    /// created), and a negative timestamp would otherwise be mistaken for "no
    /// timestamp".
    pub fn observe_age(&self, position_ms: i64, age_us: i64, playing: bool, rate: f64) -> Observed {
        let rate = if rate.is_finite() && rate > 0.0 {
            rate
        } else {
            1.0
        };
        let age_ms = age_us.max(0) as f64 / 1000.0;
        let projected = if playing {
            position_ms as f64 + age_ms * rate
        } else {
            position_ms as f64
        };
        self.observe(Sample {
            position_ms: projected.round() as i64,
            reported_at_us: 0, // zero means "valid as of now"
            playing,
            rate,
        })
    }

    /// Change playback rate, re-anchoring so the change applies from now on.
    pub fn set_rate(&self, rate: f64) {
        if !rate.is_finite() || rate <= 0.0 {
            return;
        }
        let wall = self.time.now_us();
        let mut inner = self.lock();
        if inner.ready {
            inner.base_pos_us = self.raw_us(&inner, wall);
            inner.corr_us = 0.0;
        }
        inner.base_wall_us = wall;
        inner.rate = rate;
        inner.playing = true;
    }

    /// Pause or resume without a sample, folding any pending correction in place.
    pub fn set_paused(&self, paused: bool) {
        let wall = self.time.now_us();
        let mut inner = self.lock();
        if !inner.ready {
            return;
        }
        inner.base_pos_us = self.raw_us(&inner, wall);
        inner.base_wall_us = wall;
        inner.corr_us = 0.0;
        inner.corr_set_us = wall;
        inner.playing = !paused;
        inner.rate = if paused { 0.0 } else { 1.0 };
    }

    /// Jump to an absolute position immediately.
    pub fn seek_to(&self, position_ms: i64) {
        let wall = self.time.now_us();
        let mut inner = self.lock();
        inner.base_pos_us = position_ms * 1000;
        inner.base_wall_us = wall;
        inner.corr_us = 0.0;
        inner.corr_set_us = wall;
        inner.ready = true;
        if !inner.playing {
            inner.rate = 0.0;
        }
        inner.resyncs += 1;
    }

    /// A manual correction, the equivalent of `[offset:]` for the whole track.
    pub fn set_user_offset_ms(&self, offset_ms: i64) {
        self.lock().user_offset_us = offset_ms * 1000;
    }

    pub fn user_offset_ms(&self) -> i64 {
        self.lock().user_offset_us / 1000
    }

    pub fn snapshot(&self) -> Snapshot {
        let wall = self.time.now_us();
        let inner = self.lock();
        Snapshot {
            position_ms: if inner.ready {
                self.raw_us(&inner, wall) / 1000
            } else {
                0
            },
            playing: inner.playing,
            rate: inner.rate,
            user_offset_ms: inner.user_offset_us / 1000,
            samples: inner.samples,
            resyncs: inner.resyncs,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

impl Default for MediaClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn clock() -> (MediaClock, Arc<ManualTimeSource>) {
        let src = Arc::new(ManualTimeSource::new(0));
        let clock = MediaClock::with_source(Box::new(SharedSource(src.clone())));
        (clock, src)
    }

    struct SharedSource(Arc<ManualTimeSource>);
    impl TimeSource for SharedSource {
        fn now_us(&self) -> i64 {
            self.0.now_us()
        }
    }

    fn ms(v: i64) -> i64 {
        v
    }

    #[test]
    fn extrapolates_between_samples() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(1000, 0));
        time.advance_ms(250);
        assert_eq!(clock.position_ms(), ms(1250));
        time.advance_ms(750);
        assert_eq!(clock.position_ms(), ms(2000));
    }

    #[test]
    fn accounts_for_report_age() {
        let (clock, time) = clock();
        // A report produced 300 ms ago still has to be projected forward.
        time.set(1_000_000);
        clock.observe(Sample::playing(10_000, 700_000));
        assert_eq!(clock.position_ms(), 10_300);
    }

    #[test]
    fn correction_is_continuous_then_converges() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(0, 0));
        time.advance_ms(1000);
        assert_eq!(clock.position_ms(), 1000);

        // Player actually reports 1100: we are 100 ms behind.
        let before = clock.position_ms();
        let observed = clock.observe(Sample::playing(1100, time.now_us()));
        assert!(matches!(observed, Observed::Adjusted { err_ms: 100 }));
        // No jump at the sample instant.
        assert!((clock.position_ms() - before).abs() <= 2);

        // Converged after the slew window.
        time.advance_ms(1600);
        assert!(
            (clock.position_ms() - 2700).abs() <= 5,
            "got {}",
            clock.position_ms()
        );
    }

    #[test]
    fn seek_is_applied_immediately() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(0, 0));
        time.advance_ms(1000);
        let observed = clock.observe(Sample::playing(90_000, time.now_us()));
        assert!(matches!(observed, Observed::Resynced { .. }));
        assert_eq!(clock.position_ms(), 90_000);
        assert_eq!(clock.snapshot().resyncs, 1);
    }

    #[test]
    fn pause_freezes_position() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(5000, 0));
        time.advance_ms(500);
        clock.observe(Sample::paused(5500, time.now_us()));
        time.advance_ms(10_000);
        assert_eq!(clock.position_ms(), 5500);
        assert!(!clock.is_playing());
    }

    #[test]
    fn resume_continues_from_frozen_position() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(1000, 0));
        time.advance_ms(100);
        clock.observe(Sample::paused(1100, time.now_us()));
        time.advance_ms(5000);
        clock.observe(Sample::playing(1100, time.now_us()));
        time.advance_ms(300);
        assert_eq!(clock.position_ms(), 1400);
    }

    #[test]
    fn rate_change_reanchors() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(0, 0));
        time.advance_ms(1000);
        clock.set_rate(2.0);
        time.advance_ms(500);
        assert_eq!(clock.position_ms(), 2000);
    }

    #[test]
    fn user_offset_shifts_output_only() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(1000, 0));
        clock.set_user_offset_ms(-250);
        time.advance_ms(100);
        assert_eq!(clock.position_ms(), 850);
        assert_eq!(clock.raw_position_ms(), 1100);
        assert_eq!(clock.user_offset_ms(), -250);
    }

    #[test]
    fn seek_while_paused_stays_paused() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(1000, 0));
        clock.observe(Sample::paused(1000, time.now_us()));
        clock.seek_to(42_000);
        time.advance_ms(1000);
        assert_eq!(clock.position_ms(), 42_000);
        assert!(!clock.is_playing());
    }

    #[test]
    fn jitter_stays_within_budget() {
        let (clock, time) = clock();
        let mut reported_ms = 0i64;
        clock.observe(Sample::playing(reported_ms, 0));

        // 25 ms of noise on every report, one report per 400 ms, for a minute.
        let mut worst = 0i64;
        for i in 0..150 {
            time.advance_ms(400);
            reported_ms += 400;
            let noise = [23, -21, 12, -7, 18, -14, 25, -24][i % 8];
            let sample = Sample::playing(reported_ms + noise, time.now_us());
            clock.observe(sample);
            let err = (clock.position_ms() - reported_ms).abs();
            worst = worst.max(err);
        }
        assert!(worst <= 60, "worst error {worst} ms");
    }

    /// A first report that is off, then exact ones. However often they come, the
    /// error only ever shrinks: it never swings past the player's timeline.
    #[test]
    fn frequent_reports_do_not_overshoot() {
        for every_ms in [200, 500, 1000, 2000] {
            for first_error in [300, -300] {
                let (clock, time) = clock();
                clock.observe(Sample::playing(10_000 + first_error, 0));

                let mut left = first_error.abs();
                for elapsed in (50..=6000).step_by(50) {
                    time.advance_ms(50);
                    let truth = 10_000 + elapsed;
                    if elapsed % every_ms == 0 {
                        clock.observe(Sample::playing(truth, time.now_us()));
                    }
                    // Counted from the side the error started on, so a negative
                    // number is an overshoot.
                    let now = (clock.position_ms() - truth) * first_error.signum();
                    assert!(
                        (-1..=left + 1).contains(&now),
                        "{first_error} ms off, a report every {every_ms} ms: \
                         {left} ms became {now} ms after {elapsed} ms"
                    );
                    left = now;
                }
                assert!(left <= 10, "still {left} ms off, every {every_ms} ms");
            }
        }
    }

    #[test]
    fn a_rate_change_during_a_correction_does_not_jump() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(0, 0));
        time.advance_ms(1000);
        clock.observe(Sample::playing(1300, time.now_us()));
        time.advance_ms(100);

        // The player is at 1400 by now, and the listener speeds it up.
        let before = clock.position_ms();
        clock.observe_age(1400, 0, true, 1.25);
        let after = clock.position_ms();
        assert!(
            (after - before).abs() <= 1,
            "jumped from {before} to {after}"
        );

        // The correction still finishes, at the new speed.
        time.advance_ms(1600);
        assert!(
            (clock.position_ms() - 3400).abs() <= 1,
            "got {}",
            clock.position_ms()
        );
    }

    #[test]
    fn observe_age_backdates_the_report() {
        let (clock, time) = clock();
        clock.observe(Sample::playing(0, 0));
        time.advance_ms(1000);

        // A report produced 300 ms ago saying 1.1 s projects to 1.4 s now.
        let observed = clock.observe_age(1100, 300_000, true, 1.0);
        assert_eq!(observed, Observed::Adjusted { err_ms: 400 });
        // Continuous at the sample instant, then converges.
        assert_eq!(clock.position_ms(), 1000);
        time.advance_ms(1600);
        assert_eq!(clock.position_ms(), 3000);
    }

    #[test]
    fn observe_age_of_zero_matches_observe() {
        let (a, time_a) = clock();
        let (b, time_b) = clock();
        a.observe(Sample::playing(500, 0));
        b.observe(Sample::playing(500, 0));
        time_a.advance_ms(700);
        time_b.advance_ms(700);
        a.observe_age(1200, 0, true, 1.0);
        b.observe(Sample::playing(1200, time_b.now_us()));
        assert_eq!(a.position_ms(), b.position_ms());
    }

    #[test]
    fn observe_age_works_when_the_report_predates_the_clock() {
        // The report is older than the clock has been alive: a naive
        // `now - age` produces a negative timestamp that reads as "unset".
        let (clock, time) = clock();
        time.advance_ms(20);
        clock.observe_age(0, 2_000_000, true, 1.0);
        assert_eq!(clock.position_ms(), 2_000);
    }

    #[test]
    fn observe_age_projects_by_the_playback_rate() {
        let (clock, _time) = clock();
        clock.observe(Sample::playing(0, 0));
        clock.observe_age(10_000, 500_000, true, 2.0);
        // 500 ms at 2x covers a full second of media.
        assert_eq!(clock.position_ms(), 11_000);
    }

    #[test]
    fn never_ready_before_first_sample() {
        let (clock, _) = clock();
        assert!(!clock.is_ready());
        assert_eq!(clock.position_ms(), 0);
    }
    /// A 45 minute simulated session: a timeline report every six seconds with
    /// jitter, one seek, one pause, one resume and two rate changes. The clock
    /// must track the true playhead through all of it.
    #[test]
    fn soak_forty_five_minutes_stays_locked() {
        let time = ManualTimeSource::new(0);
        let clock = MediaClock::with_source(Box::new(time.clone()));

        let step_ms = 100.0f64;
        let total_ms = 45.0 * 60_000.0;
        let mut elapsed = 0.0f64;
        let mut true_ms = 0.0f64;
        let mut playing = true;
        let mut rate = 1.0f64;
        let mut next_report = 0.0f64;
        let mut events = [false; 5];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut since_event = 10_000.0f64;

        let mut max_err = 0i64;
        let mut steady_max = 0i64;
        let mut sum_err = 0i64;
        let mut measured = 0i64;

        while elapsed < total_ms {
            time.advance_ms(step_ms as i64);
            elapsed += step_ms;
            if playing {
                true_ms += step_ms * rate;
            }

            let mut changed = false;
            if elapsed >= 300_000.0 && !events[0] {
                events[0] = true;
                true_ms = 30_000.0; // the user scrubbed back five minutes
                changed = true;
            }
            if elapsed >= 600_000.0 && !events[1] {
                events[1] = true;
                playing = false;
                changed = true;
            }
            if elapsed >= 630_000.0 && !events[2] {
                events[2] = true;
                playing = true;
                changed = true;
            }
            if elapsed >= 1_200_000.0 && !events[3] {
                events[3] = true;
                rate = 1.25;
                changed = true;
            }
            if elapsed >= 1_500_000.0 && !events[4] {
                events[4] = true;
                rate = 1.0;
                changed = true;
            }
            since_event = if changed { 0.0 } else { since_event + step_ms };

            if elapsed >= next_report || changed {
                next_report = elapsed + 6_000.0;
                // The report describes a playhead sampled shortly before we read it.
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let jitter_ms = ((seed >> 33) % 51) as f64 - 25.0;
                let age_ms = 150.0;
                let reported = true_ms - if playing { age_ms * rate } else { 0.0 } + jitter_ms;
                clock.observe_age(
                    reported.round() as i64,
                    (age_ms * 1000.0) as i64,
                    playing,
                    rate,
                );
            }

            let error = (clock.position_ms() as f64 - true_ms).abs() as i64;
            max_err = max_err.max(error);
            if since_event > 2_000.0 {
                steady_max = steady_max.max(error);
            }
            sum_err += error;
            measured += 1;
        }

        let mean = sum_err as f64 / measured as f64;
        println!(
            "soak: max {max_err} ms, steady {steady_max} ms, mean {mean:.1} ms over {measured} steps"
        );
        assert!(max_err < 150, "worst case was {max_err} ms");
        assert!(steady_max < 60, "steady state was {steady_max} ms");
        assert!(mean < 20.0, "mean error was {mean:.1} ms");
        assert!(clock.snapshot().samples > 400, "too few reports applied");
    }
}
