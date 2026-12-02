//! What a reader is allowed to return.
//!
//! The bounds come from the reference implementation: a duration beyond a day
//! or a position past the end are signs of reading the wrong address, not of an
//! unusual song.

/// One reading of a player's playhead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timeline {
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    pub playing: bool,
}

/// A day, the longest a track may claim to be.
pub const MAX_DURATION_MS: i64 = 86_400_000;

impl Timeline {
    /// Whether a reading is plausible enough to publish.
    pub fn is_plausible(&self) -> bool {
        const SLACK_MS: i64 = 2_000;
        if self.position_ms < 0 {
            return false;
        }
        match self.duration_ms {
            Some(duration) => {
                duration > 0
                    && duration <= MAX_DURATION_MS
                    && self.position_ms <= duration + SLACK_MS
            }
            // A position with no duration is still usable; the lyric decides.
            None => self.position_ms <= MAX_DURATION_MS,
        }
    }
}

/// Two readings taken moments apart agree.
///
/// A read that straddles a seek, a track change or a graph transition shows up
/// as a jump, and a jump is exactly what must not reach the clock.
pub fn agree(before: &Timeline, after: &Timeline) -> bool {
    const TOLERANCE_MS: i64 = 300;
    const DRIFT_MS: i64 = 2_000;

    if before.playing != after.playing {
        return false;
    }
    if let (Some(a), Some(b)) = (before.duration_ms, after.duration_ms) {
        if (a - b).abs() > 0 {
            return false;
        }
    }
    if !before.playing {
        return (before.position_ms - after.position_ms).abs() <= TOLERANCE_MS;
    }
    // While playing the position must move forward by about the elapsed time.
    let delta = after.position_ms - before.position_ms;
    (0..=DRIFT_MS).contains(&delta)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(position_ms: i64, duration_ms: Option<i64>, playing: bool) -> Timeline {
        Timeline {
            position_ms,
            duration_ms,
            playing,
        }
    }

    #[test]
    fn a_reading_inside_the_track_is_plausible() {
        assert!(at(58_300, Some(195_744), true).is_plausible());
        assert!(at(0, None, false).is_plausible());
    }

    #[test]
    fn nonsense_is_not() {
        assert!(!at(-1, Some(1000), true).is_plausible());
        assert!(
            !at(200_000, Some(100_000), true).is_plausible(),
            "past the end"
        );
        assert!(!at(1000, Some(0), true).is_plausible(), "zero duration");
        assert!(!at(1000, Some(MAX_DURATION_MS + 1), true).is_plausible());
    }

    #[test]
    fn a_small_overshoot_is_tolerated() {
        // Players report a position a shade past the end at the final frame.
        assert!(at(101_500, Some(100_000), true).is_plausible());
        assert!(!at(110_000, Some(100_000), true).is_plausible());
    }

    #[test]
    fn two_readings_while_playing_must_move_forward() {
        let before = at(1_000, Some(200_000), true);
        assert!(agree(&before, &at(1_500, Some(200_000), true)));
        assert!(
            !agree(&before, &at(900, Some(200_000), true)),
            "went backwards"
        );
        assert!(!agree(&before, &at(5_000, Some(200_000), true)), "jumped");
        assert!(
            !agree(&before, &at(1_500, Some(199_000), true)),
            "duration moved"
        );
        assert!(
            !agree(&before, &at(1_500, Some(200_000), false)),
            "state moved"
        );
    }

    #[test]
    fn paused_readings_only_need_to_agree() {
        let before = at(5_000, Some(200_000), false);
        assert!(agree(&before, &at(5_050, Some(200_000), false)));
        assert!(!agree(&before, &at(6_000, Some(200_000), false)));
    }
}
