//! Core lyric model shared by every layer of the renderer.
//!
//! The model deliberately keeps one representation: every line carries its own
//! start/end and, when the source format allows it, a list of syllables with
//! absolute millisecond timing. Renderers never recompute text or bounds on the
//! hot path; `Line::refresh` is the only place that does.
//!
//! Invariants maintained by the constructors and by [`Lyrics::normalize`]:
//! - `end_ms >= start_ms`
//! - syllables are ordered by `start_ms`
//! - `text` equals the concatenation of the syllable texts

#![forbid(unsafe_code)]

use std::fmt;

/// How precisely a lyric file is timed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncKind {
    /// Plain text, no timing at all.
    #[default]
    Unsynced,
    /// One timestamp per line.
    Line,
    /// Per-character or per-word timing.
    Syllable,
    /// Some lines are syllable synced, some only line synced.
    Mixed,
}

impl SyncKind {
    pub fn is_synced(self) -> bool {
        !matches!(self, SyncKind::Unsynced)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SyncKind::Unsynced => "unsynced",
            SyncKind::Line => "line",
            SyncKind::Syllable => "syllable",
            SyncKind::Mixed => "mixed",
        }
    }
}

/// Which voice a line belongs to.
///
/// `Background` covers the parenthesised backing vocals that TTML marks with
/// `ttm:role="x-bg"` and that the Lyricify Syllable format encodes as `p >= 6`.
/// `DuetLeft` / `DuetRight` come from the `p % 3` alignment code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord)]
pub enum Role {
    #[default]
    Lead,
    Background,
    DuetLeft,
    DuetRight,
}

impl Role {
    pub fn is_background(self) -> bool {
        matches!(self, Role::Background)
    }

    /// Stable name for the event stream: `lead`, `background`, `duet-left`,
    /// `duet-right`.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Lead => "lead",
            Role::Background => "background",
            Role::DuetLeft => "duet-left",
            Role::DuetRight => "duet-right",
        }
    }
}

/// One timed fragment of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Syllable {
    pub start_ms: i64,
    pub dur_ms: u32,
    pub text: String,
}

impl Syllable {
    pub fn new(text: impl Into<String>, start_ms: i64, dur_ms: u32) -> Self {
        Self {
            start_ms,
            dur_ms,
            text: text.into(),
        }
    }

    pub fn end_ms(&self) -> i64 {
        self.start_ms + i64::from(self.dur_ms)
    }

    /// Progress through this syllable, clamped to `0.0..=1.0`.
    pub fn progress_at(&self, t_ms: i64) -> f32 {
        if self.dur_ms == 0 {
            return if t_ms >= self.start_ms { 1.0 } else { 0.0 };
        }
        let elapsed = (t_ms - self.start_ms).clamp(0, i64::from(self.dur_ms));
        (elapsed as f32 / self.dur_ms as f32).clamp(0.0, 1.0)
    }
}

/// A reading drawn above a run of characters, as Japanese lyrics need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ruby {
    /// Character index into [`Line::text`].
    pub start: usize,
    /// Number of characters annotated.
    pub len: usize,
    /// The reading, usually kana.
    pub reading: String,
}

/// One lyric line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub translation: Option<String>,
    /// Romanised text when a source supplies one (TTML `ttm:role="x-roman"`,
    /// Apple Music transliterations). Never synthesised here.
    pub romanization: Option<String>,
    pub syllables: Vec<Syllable>,
    pub role: Role,
    pub ruby: Vec<Ruby>,
}

impl Line {
    /// A line with no per-word timing.
    pub fn plain(text: impl Into<String>, start_ms: i64, end_ms: i64) -> Self {
        Self {
            start_ms,
            end_ms: end_ms.max(start_ms),
            text: text.into(),
            translation: None,
            romanization: None,
            syllables: Vec::new(),
            role: Role::Lead,
            ruby: Vec::new(),
        }
    }

    /// Build a line from timed fragments, deriving text and bounds.
    pub fn from_syllables(mut syllables: Vec<Syllable>, role: Role) -> Self {
        syllables.sort_by_key(|s| s.start_ms);
        let start_ms = syllables.first().map(|s| s.start_ms).unwrap_or(0);
        let end_ms = syllables
            .iter()
            .map(|s| s.end_ms())
            .max()
            .unwrap_or(start_ms);
        let text = syllables
            .iter()
            .map(|s| s.text.as_str())
            .collect::<String>();
        Self {
            start_ms,
            end_ms,
            text,
            translation: None,
            romanization: None,
            syllables,
            role,
            ruby: Vec::new(),
        }
    }

    pub fn is_syllable_synced(&self) -> bool {
        !self.syllables.is_empty()
    }

    pub fn duration_ms(&self) -> i64 {
        (self.end_ms - self.start_ms).max(0)
    }

    pub fn contains(&self, t_ms: i64) -> bool {
        t_ms >= self.start_ms && t_ms < self.end_ms
    }

    /// Recompute `text`, `start_ms` and `end_ms` from the syllables.
    ///
    /// Call this after mutating `syllables`; everything else assumes the
    /// derived fields already agree with them.
    pub fn refresh(&mut self) {
        if self.syllables.is_empty() {
            if self.end_ms < self.start_ms {
                self.end_ms = self.start_ms;
            }
            return;
        }
        self.syllables.sort_by_key(|s| s.start_ms);
        self.text = self.syllables.iter().map(|s| s.text.as_str()).collect();
        self.start_ms = self
            .syllables
            .first()
            .map(|s| s.start_ms)
            .unwrap_or(self.start_ms);
        self.end_ms = self
            .syllables
            .iter()
            .map(|s| s.end_ms())
            .max()
            .unwrap_or(self.start_ms);
    }

    /// The syllable covering `t_ms`, plus its progress, or `None` before/after.
    pub fn syllable_at(&self, t_ms: i64) -> Option<(usize, f32)> {
        let idx = self.syllables.iter().position(|s| t_ms < s.end_ms())?;
        let syl = &self.syllables[idx];
        if t_ms < syl.start_ms {
            return None;
        }
        Some((idx, syl.progress_at(t_ms)))
    }

    /// Fraction of the line elapsed, clamped.
    pub fn progress_at(&self, t_ms: i64) -> f32 {
        let dur = self.duration_ms();
        if dur <= 0 {
            return if t_ms >= self.start_ms { 1.0 } else { 0.0 };
        }
        let elapsed = (t_ms - self.start_ms).clamp(0, dur);
        (elapsed as f32 / dur as f32).clamp(0.0, 1.0)
    }
}

/// Track level metadata carried by the source format.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub by: Option<String>,
    /// Declared duration in milliseconds, if the source states one.
    pub length_ms: Option<i64>,
    /// Offset applied to every timestamp, in milliseconds.
    pub offset_ms: i64,
}

/// A parsed lyric document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lyrics {
    pub meta: Meta,
    pub lines: Vec<Line>,
    pub sync: SyncKind,
}

/// A structural problem found by [`Lyrics::validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    Empty,
    NoTiming,
    OutOfOrder { index: usize },
    NegativeDuration { index: usize },
    Overlap { index: usize, by_ms: i64 },
    SyllableOutsideLine { index: usize },
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Issue::Empty => write!(f, "no lines"),
            Issue::NoTiming => write!(f, "no line carries timing"),
            Issue::OutOfOrder { index } => {
                write!(f, "line {index} starts before line {}", index - 1)
            }
            Issue::NegativeDuration { index } => write!(f, "line {index} ends before it starts"),
            Issue::Overlap { index, by_ms } => {
                write!(f, "line {index} overlaps the previous by {by_ms} ms")
            }
            Issue::SyllableOutsideLine { index } => {
                write!(f, "line {index} has syllables outside its bounds")
            }
        }
    }
}

impl Lyrics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Sort lines, recompute derived fields and derive [`SyncKind`].
    ///
    /// The sort is stable and only orders by start time, so lines that share a
    /// timestamp (a lead line and its backing vocal, for example) keep the order
    /// the source file used.
    pub fn normalize(&mut self) {
        for line in &mut self.lines {
            line.refresh();
        }
        self.lines.sort_by(|a, b| a.start_ms.cmp(&b.start_ms));
        self.sync = derive_sync(&self.lines);
    }

    /// End of the last line, in milliseconds.
    pub fn total_duration_ms(&self) -> i64 {
        self.lines.iter().map(|l| l.end_ms).max().unwrap_or(0)
    }

    /// Index of the line that covers `t_ms`, if any. Gaps return `None`.
    pub fn covering_index(&self, t_ms: i64) -> Option<usize> {
        let pos = self.lines.partition_point(|l| l.start_ms <= t_ms);
        if pos == 0 {
            return None;
        }
        let idx = pos - 1;
        if self.lines[idx].contains(t_ms) {
            Some(idx)
        } else {
            None
        }
    }

    /// Index of the last line that has started at `t_ms`.
    ///
    /// Unlike [`Lyrics::covering_index`] this returns the previous line during
    /// instrumental gaps, which is what an overlay usually wants to keep on
    /// screen.
    pub fn active_index(&self, t_ms: i64) -> Option<usize> {
        let pos = self.lines.partition_point(|l| l.start_ms <= t_ms);
        pos.checked_sub(1)
    }

    pub fn validate(&self) -> Vec<Issue> {
        let mut issues = Vec::new();
        if self.lines.is_empty() {
            issues.push(Issue::Empty);
            return issues;
        }
        if !self.lines.iter().any(|l| l.end_ms > l.start_ms) {
            issues.push(Issue::NoTiming);
        }
        for (i, line) in self.lines.iter().enumerate() {
            if line.end_ms < line.start_ms {
                issues.push(Issue::NegativeDuration { index: i });
            }
            if i > 0 {
                let prev = &self.lines[i - 1];
                if line.start_ms < prev.start_ms {
                    issues.push(Issue::OutOfOrder { index: i });
                } else if line.start_ms < prev.end_ms
                    && line.role != Role::Background
                    && prev.role != Role::Background
                {
                    // Backing vocals are supposed to overlap the lead line, so an
                    // overlap involving either side is not a defect.
                    issues.push(Issue::Overlap {
                        index: i,
                        by_ms: prev.end_ms - line.start_ms,
                    });
                }
            }
            if line.is_syllable_synced() {
                let outside = line
                    .syllables
                    .iter()
                    .any(|s| s.start_ms < line.start_ms || s.end_ms() > line.end_ms);
                if outside {
                    issues.push(Issue::SyllableOutsideLine { index: i });
                }
            }
        }
        issues
    }

    /// Start a reusable cursor for frame-by-frame lookups.
    pub fn cursor(&self) -> Cursor {
        Cursor::default()
    }
}

fn derive_sync(lines: &[Line]) -> SyncKind {
    if lines.is_empty() {
        return SyncKind::Unsynced;
    }
    let timed = lines.iter().filter(|l| l.end_ms > l.start_ms).count();
    if timed == 0 {
        return SyncKind::Unsynced;
    }
    let syl = lines.iter().filter(|l| l.is_syllable_synced()).count();
    if syl == 0 {
        SyncKind::Line
    } else if syl == lines.len() {
        SyncKind::Syllable
    } else {
        SyncKind::Mixed
    }
}

/// O(1) lookup for playback that mostly moves forward.
///
/// Mirrors the cursor strategy used by the C++ reference implementation: keep
/// the last hit, verify it still covers the query, then fall back to a binary
/// search over the whole slice. A monotonically advancing clock therefore costs
/// one comparison per frame.
#[derive(Debug, Clone, Default)]
pub struct Cursor {
    last: Option<usize>,
}

impl Cursor {
    pub fn new() -> Self {
        Self { last: None }
    }

    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Last line that has started at `t_ms`, updating the cached index.
    ///
    /// When a backing vocal shares a timestamp with its lead line, the lead wins:
    /// otherwise the overlay would show "(oh yeah)" as the current lyric.
    pub fn active(&mut self, lines: &[Line], t_ms: i64) -> Option<usize> {
        if lines.is_empty() {
            self.last = None;
            return None;
        }
        if let Some(i) = self.last {
            if i < lines.len() && lines[i].start_ms <= t_ms {
                if i + 1 == lines.len() || lines[i + 1].start_ms > t_ms {
                    let idx = prefer_lead(lines, i);
                    self.last = Some(idx);
                    return Some(idx);
                }
                if lines[i + 1].start_ms <= t_ms
                    && (i + 2 == lines.len() || lines[i + 2].start_ms > t_ms)
                {
                    let idx = prefer_lead(lines, i + 1);
                    self.last = Some(idx);
                    return Some(idx);
                }
            }
        }
        let pos = lines.partition_point(|l| l.start_ms <= t_ms);
        let idx = pos.checked_sub(1).map(|i| prefer_lead(lines, i));
        self.last = idx;
        idx
    }

    /// Line that strictly covers `t_ms`, if any.
    pub fn covering(&mut self, lines: &[Line], t_ms: i64) -> Option<usize> {
        let idx = self.active(lines, t_ms)?;
        if lines[idx].contains(t_ms) {
            Some(idx)
        } else {
            None
        }
    }
}

/// Walk back over lines that start at the same instant while they are backing
/// vocals, so the lead line wins a tie.
fn prefer_lead(lines: &[Line], mut idx: usize) -> usize {
    while idx > 0
        && lines[idx].role == Role::Background
        && lines[idx - 1].start_ms == lines[idx].start_ms
    {
        idx -= 1;
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syl(text: &str, start: i64, dur: u32) -> Syllable {
        Syllable::new(text, start, dur)
    }

    #[test]
    fn from_syllables_derives_text_and_bounds() {
        let line = Line::from_syllables(
            vec![syl("Hello ", 1000, 400), syl("world", 1400, 600)],
            Role::Lead,
        );
        assert_eq!(line.text, "Hello world");
        assert_eq!(line.start_ms, 1000);
        assert_eq!(line.end_ms, 2000);
        assert_eq!(line.duration_ms(), 1000);
    }

    #[test]
    fn from_syllables_sorts_by_start() {
        let line = Line::from_syllables(vec![syl("b", 1500, 100), syl("a", 1000, 500)], Role::Lead);
        assert_eq!(line.text, "ab");
        assert_eq!(line.start_ms, 1000);
    }

    #[test]
    fn syllable_progress_is_clamped() {
        let s = syl("x", 1000, 500);
        assert_eq!(s.progress_at(900), 0.0);
        assert!((s.progress_at(1250) - 0.5).abs() < 1e-6);
        assert_eq!(s.progress_at(2000), 1.0);
    }

    #[test]
    fn syllable_at_reports_index_and_fraction() {
        let line = Line::from_syllables(vec![syl("ab", 0, 500), syl("cd", 500, 500)], Role::Lead);
        assert_eq!(line.syllable_at(100), Some((0, 0.2)));
        let (idx, frac) = line.syllable_at(750).unwrap();
        assert_eq!(idx, 1);
        assert!((frac - 0.5).abs() < 1e-6);
        assert_eq!(line.syllable_at(5000), None);
    }

    #[test]
    fn cursor_tracks_forward_playback() {
        let mut lyrics = Lyrics::new();
        lyrics.lines = vec![
            Line::plain("one", 0, 1000),
            Line::plain("two", 1000, 2000),
            Line::plain("three", 3000, 4000),
        ];
        lyrics.normalize();
        let mut cursor = lyrics.cursor();
        assert_eq!(cursor.active(&lyrics.lines, 0), Some(0));
        assert_eq!(cursor.active(&lyrics.lines, 1200), Some(1));
        assert_eq!(cursor.active(&lyrics.lines, 3500), Some(2));
    }

    #[test]
    fn cursor_returns_previous_line_in_gaps() {
        let lyrics = Lyrics {
            lines: vec![Line::plain("one", 0, 1000), Line::plain("two", 3000, 4000)],
            ..Lyrics::new()
        };
        let mut cursor = lyrics.cursor();
        assert_eq!(cursor.active(&lyrics.lines, 2000), Some(0));
        assert_eq!(cursor.covering(&lyrics.lines, 2000), None);
        assert_eq!(cursor.covering(&lyrics.lines, 500), Some(0));
    }

    #[test]
    fn cursor_handles_backwards_seek() {
        let lyrics = Lyrics {
            lines: vec![
                Line::plain("one", 0, 1000),
                Line::plain("two", 1000, 2000),
                Line::plain("three", 2000, 3000),
            ],
            ..Lyrics::new()
        };
        let mut cursor = lyrics.cursor();
        assert_eq!(cursor.active(&lyrics.lines, 2500), Some(2));
        assert_eq!(cursor.active(&lyrics.lines, 100), Some(0));
        assert_eq!(cursor.active(&lyrics.lines, 0), Some(0));
    }

    #[test]
    fn cursor_before_first_line_is_none() {
        let lyrics = Lyrics {
            lines: vec![Line::plain("one", 1000, 2000)],
            ..Lyrics::new()
        };
        let mut cursor = lyrics.cursor();
        assert_eq!(cursor.active(&lyrics.lines, 0), None);
        assert_eq!(cursor.active(&lyrics.lines, 1000), Some(0));
    }

    #[test]
    fn normalize_sorts_and_derives_sync() {
        let mut lyrics = Lyrics {
            lines: vec![
                Line::from_syllables(vec![syl("b", 2000, 500)], Role::Lead),
                Line::from_syllables(vec![syl("a", 1000, 500)], Role::Lead),
            ],
            ..Lyrics::new()
        };
        lyrics.normalize();
        assert_eq!(lyrics.lines[0].text, "a");
        assert_eq!(lyrics.sync, SyncKind::Syllable);
        assert_eq!(lyrics.total_duration_ms(), 2500);
    }

    #[test]
    fn validate_flags_overlap_and_order() {
        let lyrics = Lyrics {
            lines: vec![Line::plain("a", 0, 2000), Line::plain("b", 1000, 1500)],
            ..Lyrics::new()
        };
        let issues = lyrics.validate();
        assert!(issues.iter().any(|i| matches!(
            i,
            Issue::Overlap {
                index: 1,
                by_ms: 1000
            }
        )));
    }

    #[test]
    fn validate_flags_syllables_outside_line() {
        let mut line = Line::from_syllables(vec![syl("a", 1000, 100)], Role::Lead);
        line.syllables[0].dur_ms = 5000;
        line.text = "a".into();
        let lyrics = Lyrics {
            lines: vec![line],
            ..Lyrics::new()
        };
        assert_eq!(
            lyrics
                .validate()
                .into_iter()
                .find(|i| matches!(i, Issue::SyllableOutsideLine { .. })),
            Some(Issue::SyllableOutsideLine { index: 0 })
        );
    }

    #[test]
    fn validate_ignores_background_vocal_overlap() {
        let mut a = Line::plain("lead", 0, 4000);
        a.role = Role::Lead;
        let mut b = Line::plain("(backing)", 1000, 3000);
        b.role = Role::Background;
        let lyrics = Lyrics {
            lines: vec![a, b],
            ..Lyrics::new()
        };
        assert!(lyrics.validate().is_empty(), "{:?}", lyrics.validate());
    }

    #[test]
    fn cursor_prefers_lead_line_over_backing_vocal() {
        let lead = Line::plain("lead", 0, 4000);
        let mut background = Line::plain("(backing)", 0, 3000);
        background.role = Role::Background;

        let lyrics = Lyrics {
            lines: vec![lead.clone(), background.clone()],
            ..Lyrics::new()
        };
        let mut cursor = lyrics.cursor();
        assert_eq!(cursor.active(&lyrics.lines, 1000), Some(0));

        // Order in the file must not matter.
        let lyrics = Lyrics {
            lines: vec![background, lead],
            ..Lyrics::new()
        };
        let mut cursor = lyrics.cursor();
        assert_eq!(cursor.active(&lyrics.lines, 1000), Some(1));
    }

    #[test]
    fn empty_lyrics_validate_to_empty_issue() {
        let lyrics = Lyrics::new();
        assert_eq!(lyrics.validate(), vec![Issue::Empty]);
        assert_eq!(lyrics.sync, SyncKind::Unsynced);
    }
}
