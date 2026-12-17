//! Turns a stream of audio samples into band levels a spectrum can draw.
//!
//! No dependencies: the FFT is a small radix-2 transform, which is enough for
//! 64 bands at 60 Hz. The analyser owns a ring buffer so callers only push
//! frames; the audio thread never allocates after construction.

use std::time::Duration;

/// Logarithmic band edges and the FFT that feeds them.
pub struct Analyzer {
    sample_rate: f32,
    size: usize,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    ring: Vec<f32>,
    position: usize,
    filled: usize,
    /// Set when samples arrived since the last tick.
    pending: bool,
    /// How long the last samples have been here.
    quiet: Duration,
    /// The levels of the last window, which the bands move toward.
    levels: Vec<f32>,
    bands: Vec<f32>,
    ranges: Vec<(usize, usize)>,
    dynamics: Dynamics,
    previous_bass: f32,
}

/// Smoothed frequency levels and a short envelope for bass attacks.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dynamics {
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub beat: f32,
}

const LOW_HZ: f32 = 30.0;
const HIGH_HZ: f32 = 16_000.0;
const FLOOR_DB: f32 = -80.0;

/// How much of the distance to a lower level is left after a 60th of a second.
const RELEASE: f32 = 0.82;

/// Without new samples for this long, the audio has stopped.
///
/// Audio comes in blocks that have nothing to do with the frame rate: OBS hands
/// over 1024 samples every 21 ms. A frame without a block is normal, and it must
/// not look like silence.
const STOPPED: Duration = Duration::from_millis(100);

impl Analyzer {
    /// `band_count` bands from 30 Hz to 16 kHz, on a `size`-point transform.
    pub fn new(sample_rate: f32, size: usize, band_count: usize) -> Self {
        let size = size.next_power_of_two().max(64);
        let mut window = Vec::with_capacity(size);
        for i in 0..size {
            let t = i as f32 / size as f32;
            window.push(0.5 - 0.5 * (std::f32::consts::TAU * t).cos());
        }
        let mut analyzer = Self {
            sample_rate,
            size,
            window,
            re: vec![0.0; size],
            im: vec![0.0; size],
            ring: vec![0.0; size],
            position: 0,
            filled: 0,
            pending: false,
            quiet: Duration::ZERO,
            levels: vec![0.0; band_count.max(1)],
            bands: vec![0.0; band_count.max(1)],
            ranges: Vec::new(),
            dynamics: Dynamics::default(),
            previous_bass: 0.0,
        };
        analyzer.ranges = band_ranges(sample_rate, size, analyzer.bands.len());
        analyzer
    }

    /// Sample rate the bands were built for.
    pub fn rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn band_count(&self) -> usize {
        self.bands.len()
    }

    /// Push interleaved or mono samples; stereo is mixed down.
    pub fn push(&mut self, samples: &[f32], channels: usize) {
        let channels = channels.max(1);
        for frame in samples.chunks(channels) {
            let sum: f32 = frame.iter().take(channels).sum();
            let mono = if channels > 1 {
                sum / channels as f32
            } else {
                sum
            };
            self.ring[self.position] = mono;
            self.position = (self.position + 1) % self.size;
            self.filled = (self.filled + 1).min(self.size);
            self.pending = true;
        }
    }

    /// Push planar stereo frames, the layout libobs delivers.
    pub fn push_planar(&mut self, left: &[f32], right: &[f32]) {
        let frames = left.len().min(right.len());
        if frames == 0 {
            return;
        }
        for i in 0..frames {
            self.ring[self.position] = (left[i] + right[i]) * 0.5;
            self.position = (self.position + 1) % self.size;
            self.filled = (self.filled + 1).min(self.size);
        }
        self.pending = true;
    }

    /// Move the bands on by the time since the last call, usually one frame.
    ///
    /// A call with no audio moves the levels toward what was heard last and lets
    /// them fall once the audio stops. They fall equally fast at every frame rate.
    pub fn tick(&mut self, elapsed: Duration) {
        if std::mem::take(&mut self.pending) {
            self.quiet = Duration::ZERO;
            if self.filled == self.size {
                self.analyse();
            }
        } else {
            self.quiet = self.quiet.saturating_add(elapsed);
            if self.quiet > STOPPED {
                self.levels.fill(0.0);
            }
        }

        let rest = RELEASE.powf(elapsed.as_secs_f32() * 60.0);
        for (band, level) in self.bands.iter_mut().zip(&self.levels) {
            // Rise immediately, fall slowly: a bar should jump on a kick and
            // settle over a few frames.
            *band = if level > band {
                *level
            } else {
                level + (*band - level) * rest
            };
        }
        // Use the actual bin edges: at low frequencies FFT resolution
        // prevents the logarithmic bands from being spaced uniformly.
        let mut dynamics = Dynamics::default();
        let mut bass = 0.0_f32;
        let hz_per_bin = self.sample_rate / self.size as f32;
        for (i, &(start, _)) in self.ranges.iter().enumerate() {
            let hz = start as f32 * hz_per_bin;
            // Suppress quiet background energy in the logarithmic display.
            let level = self.bands[i].powi(2);
            if hz < 250.0 {
                dynamics.bass = dynamics.bass.max(level);
                bass = bass.max(self.levels[i]);
            } else if hz < 4000.0 {
                dynamics.mid = dynamics.mid.max(level);
            } else {
                dynamics.treble = dynamics.treble.max(level);
            }
        }
        // A rising edge, not a sustained note, triggers a hit. Ignore rises
        // under 4 dB and let the pulse decay even on frames without a block.
        let attack = ((bass - self.previous_bass - 0.05) * 5.0).clamp(0.0, 1.0);
        self.previous_bass = bass;
        dynamics.beat =
            (attack * bass).max(self.dynamics.beat * (-elapsed.as_secs_f32() / 0.15).exp());
        self.dynamics = dynamics;
    }

    pub fn dynamics(&self) -> Dynamics {
        self.dynamics
    }

    /// Read the level of every band out of the window.
    fn analyse(&mut self) {
        // Oldest sample first, so a Hann window lands in time order.
        for i in 0..self.size {
            let index = (self.position + i) % self.size;
            self.re[i] = self.ring[index] * self.window[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im);

        let scale = 2.0 / self.size as f32;
        for (level, (start, end)) in self.levels.iter_mut().zip(&self.ranges) {
            let mut peak: f32 = 0.0;
            for bin in *start..*end {
                let magnitude =
                    (self.re[bin] * self.re[bin] + self.im[bin] * self.im[bin]).sqrt() * scale;
                peak = peak.max(magnitude);
            }
            *level = to_level(peak);
        }
    }

    pub fn bands(&self) -> &[f32] {
        &self.bands
    }

    /// Peak across all bands, `0.0..=1.0`, for a single-level readout.
    pub fn peak(&self) -> f32 {
        self.bands.iter().copied().fold(0.0, f32::max)
    }
}

/// Fit band levels to another number of bars, across the same frequency range.
///
/// With fewer bars each one shows the loudest band of its group, so no band drops
/// out of the picture. With more, each extra bar takes the level between its
/// neighbours.
pub fn resample(levels: &[f32], count: usize) -> Vec<f32> {
    let bands = levels.len();
    if bands == 0 {
        return vec![0.0; count];
    }
    (0..count)
        .map(|bar| {
            if count <= bands {
                let group = bar * bands / count..(bar + 1) * bands / count;
                levels[group].iter().copied().fold(0.0, f32::max)
            } else {
                let position = bar as f32 * bands as f32 / count as f32;
                let band = (position as usize).min(bands - 1);
                let next = levels.get(band + 1).unwrap_or(&levels[band]);
                levels[band] + (next - levels[band]) * (position - band as f32)
            }
        })
        .collect()
}

fn to_level(magnitude: f32) -> f32 {
    if magnitude <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * magnitude.log10();
    ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

/// Bin ranges for logarithmically spaced bands, each at least one bin wide.
fn band_ranges(sample_rate: f32, size: usize, count: usize) -> Vec<(usize, usize)> {
    let nyquist = sample_rate * 0.5;
    let high = HIGH_HZ.min(nyquist * 0.9);
    let bin_hz = sample_rate / size as f32;
    let ratio = (high / LOW_HZ).powf(1.0 / count as f32);
    let mut out = Vec::with_capacity(count);
    let mut previous = 0;
    for i in 0..count {
        let low = LOW_HZ * ratio.powi(i as i32);
        let next = LOW_HZ * ratio.powi(i as i32 + 1);
        let start = ((low / bin_hz).round() as usize).max(previous);
        let end = ((next / bin_hz).round() as usize).max(start + 1);
        let end = end.min(size / 2).max(start + 1);
        out.push((start, end));
        previous = end;
    }
    out
}

/// In-place radix-2 FFT; `len` must be a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    if n <= 1 {
        return;
    }
    // Bit-reversal permutation.
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    // Butterflies.
    let mut len = 2;
    while len <= n {
        let angle = -std::f32::consts::TAU / len as f32;
        let (sin, cos) = angle.sin_cos();
        let half = len / 2;
        for start in (0..n).step_by(len) {
            let mut wr = 1.0;
            let mut wi = 0.0;
            for k in 0..half {
                let a = start + k;
                let b = a + half;
                let tr = wr * re[b] - wi * im[b];
                let ti = wr * im[b] + wi * re[b];
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let next_wr = wr * cos - wi * sin;
                wi = wr * sin + wi * cos;
                wr = next_wr;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(16_667);

    fn sine(hz: f32, samples: usize, rate: f32) -> Vec<f32> {
        (0..samples)
            .map(|i| (std::f32::consts::TAU * hz * i as f32 / rate).sin())
            .collect()
    }

    fn loudest(analyzer: &Analyzer) -> usize {
        analyzer
            .bands()
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap()
    }

    /// The band whose range contains `hz`.
    fn band_of(analyzer: &Analyzer, hz: f32) -> usize {
        let bin = (hz / (analyzer.rate() / analyzer.size as f32)).round() as usize;
        analyzer
            .ranges
            .iter()
            .position(|(start, end)| bin >= *start && bin < *end)
            .expect("a band covers this frequency")
    }

    #[test]
    fn dynamics_separate_tones_and_do_not_retrigger_a_held_bass_note() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        let dt = Duration::from_millis(20);
        let bass = sine(93.75, 2048, 48_000.0);
        analyzer.push(&bass, 1);
        analyzer.tick(dt);
        let d = analyzer.dynamics();
        assert!(d.bass > 0.5 && d.beat > 0.5 && d.mid < 0.05 && d.treble < 0.05);
        for _ in 0..60 {
            analyzer.push(&bass, 1);
            analyzer.tick(dt);
        }
        let held = analyzer.dynamics();
        assert!(held.bass > 0.5 && held.beat < 0.01);
        for _ in 0..60 {
            analyzer.tick(dt);
        }
        assert!(analyzer.dynamics().bass < 0.01);
        analyzer.push(&sine(1500.0, 2048, 48_000.0), 1);
        analyzer.tick(dt);
        let mid = analyzer.dynamics();
        assert!(mid.mid > 0.5 && mid.beat < 0.01 && mid.treble < 0.05);
    }

    #[test]
    fn a_sine_lands_in_its_band() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(440.0, 8192, 48_000.0), 1);
        analyzer.tick(FRAME);
        let expected = band_of(&analyzer, 440.0);
        assert_eq!(loudest(&analyzer), expected);
        assert!(
            analyzer.bands()[expected] > 0.7,
            "{}",
            analyzer.bands()[expected]
        );
    }

    #[test]
    fn bass_and_treble_land_apart() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(80.0, 8192, 48_000.0), 1);
        analyzer.tick(FRAME);
        let bass = loudest(&analyzer);

        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(6000.0, 8192, 48_000.0), 1);
        analyzer.tick(FRAME);
        let treble = loudest(&analyzer);
        assert!(bass < treble, "{bass} then {treble}");
    }

    #[test]
    fn silence_floors_every_band() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&vec![0.0; 8192], 1);
        analyzer.tick(FRAME);
        assert!(analyzer.peak() == 0.0);
    }

    #[test]
    fn levels_decay_when_the_audio_stops() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(440.0, 8192, 48_000.0), 1);
        analyzer.tick(FRAME);
        let loud = analyzer.peak();
        for _ in 0..14 {
            analyzer.tick(FRAME);
        }
        let quiet = analyzer.peak();
        assert!(quiet < loud * 0.5, "{loud} then {quiet}");
        assert!(quiet > 0.0, "decay leaves something on screen");
    }

    /// Play a tone for a second, then nothing, the way OBS delivers audio: in
    /// blocks of 1024 samples, whatever the frame rate. Returns the peak of every
    /// frame with the time it was drawn at.
    fn tone_then_nothing(frames_per_second: u32) -> Vec<(f32, f32)> {
        const RATE: f32 = 48_000.0;
        const BLOCK: usize = 1024;
        let tone = sine(440.0, RATE as usize, RATE);
        let mut blocks = tone.chunks_exact(BLOCK).enumerate().peekable();
        let mut analyzer = Analyzer::new(RATE, 2048, 64);
        let elapsed = Duration::from_secs(1) / frames_per_second;
        (1..=frames_per_second * 2)
            .map(|frame| {
                let now = frame as f32 / frames_per_second as f32;
                let heard = |block: &(usize, &[f32])| ((block.0 + 1) * BLOCK) as f32 / RATE <= now;
                while let Some((_, block)) = blocks.next_if(heard) {
                    analyzer.push_planar(block, block);
                }
                analyzer.tick(elapsed);
                (now, analyzer.peak())
            })
            .collect()
    }

    #[test]
    fn a_steady_tone_is_steady_at_every_frame_rate() {
        for frames_per_second in [24, 30, 60, 75, 144, 240] {
            let peaks = tone_then_nothing(frames_per_second);
            let steady = peaks.iter().filter(|(at, _)| (0.3..1.0).contains(at));
            let (low, high) = steady.fold((1.0f32, 0.0f32), |(low, high), (_, peak)| {
                (low.min(*peak), high.max(*peak))
            });
            assert!(high > 0.9, "{frames_per_second} fps: {high}");
            assert!(
                high - low < 0.01,
                "{frames_per_second} fps: {low} to {high}"
            );
        }
    }

    #[test]
    fn bars_fall_equally_fast_at_every_frame_rate() {
        let fallen = |frames_per_second| {
            let peaks = tone_then_nothing(frames_per_second);
            let half = peaks.iter().find(|(at, peak)| *at > 1.0 && *peak < 0.5);
            half.expect("it falls").0
        };
        // The level falls to half within 3.5 sixtieths once the audio counts as stopped.
        let expected = 1.0 + 0.1 + 3.5 / 60.0;
        for frames_per_second in [24, 60, 144, 240] {
            let at = fallen(frames_per_second);
            assert!(
                (at - expected).abs() < 0.05,
                "{frames_per_second} fps: {at}"
            );
        }
    }

    #[test]
    fn falling_bars_move_on_frames_without_audio_too() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(440.0, 2048, 48_000.0), 1);
        analyzer.tick(FRAME);
        analyzer.push(&[0.0; 2048], 1);
        let mut last = analyzer.peak();
        for frame in 0..5 {
            // Only the first of these has a new block.
            analyzer.tick(FRAME);
            let peak = analyzer.peak();
            assert!(peak < last * 0.9, "frame {frame}: {last} then {peak}");
            last = peak;
        }
    }

    #[test]
    fn stereo_is_mixed_down() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        let mono = sine(440.0, 8192, 48_000.0);
        let mut stereo = Vec::with_capacity(mono.len() * 2);
        for sample in &mono {
            stereo.push(*sample);
            stereo.push(*sample);
        }
        analyzer.push(&stereo, 2);
        analyzer.tick(FRAME);
        let level = analyzer.peak();
        assert!(level > 0.7, "{level}");
    }

    #[test]
    fn bands_are_ordered_and_cover_the_range() {
        let analyzer = Analyzer::new(48_000.0, 2048, 64);
        for pairs in analyzer.ranges.windows(2) {
            assert!(pairs[0].0 < pairs[1].0, "bands move upward");
        }
        let last = *analyzer.ranges.last().unwrap();
        assert!(last.1 <= analyzer.size / 2 + 1);
    }

    #[test]
    fn resampling_keeps_every_peak_and_the_whole_range() {
        let levels: Vec<f32> = (0..64).map(|i| i as f32 / 64.0).collect();
        assert_eq!(resample(&levels, 64), levels);

        // Every band belongs to exactly one bar, whatever the ratio.
        for count in 1..=64 {
            for band in 0..64 {
                let mut one = vec![0.0; 64];
                one[band] = 1.0;
                let bars = resample(&one, count);
                assert_eq!(bars.len(), count);
                let lit = bars.iter().filter(|bar| **bar == 1.0).count();
                assert_eq!(lit, 1, "band {band} with {count} bars");
            }
        }
        assert_eq!(resample(&levels, 32)[31], levels[63]);
    }

    #[test]
    fn resampling_to_more_bars_fills_in_between() {
        assert_eq!(resample(&[0.25, 0.75], 4), [0.25, 0.5, 0.75, 0.75]);
        let three = [0.0, 0.5, 0.25];
        assert_eq!(resample(&three, 6), [0.0, 0.25, 0.5, 0.375, 0.25, 0.25]);
        let bars = resample(&[0.5; 64], 128);
        assert_eq!(bars, vec![0.5; 128], "no bar stays dark");
        assert_eq!(resample(&[], 3), [0.0; 3]);
    }

    #[test]
    fn a_short_push_does_not_report_energy() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(440.0, 64, 48_000.0), 1);
        analyzer.tick(FRAME);
        assert_eq!(analyzer.peak(), 0.0);
    }

    #[test]
    fn planar_stereo_matches_the_interleaved_path() {
        let mono = sine(440.0, 8192, 48_000.0);
        let mut planar = Analyzer::new(48_000.0, 2048, 64);
        planar.push_planar(&mono, &mono);
        planar.tick(FRAME);

        let mut interleaved = Analyzer::new(48_000.0, 2048, 64);
        interleaved.push(&mono, 1);
        interleaved.tick(FRAME);

        let (a, b) = (planar.peak(), interleaved.peak());
        assert!((a - b).abs() < 0.01, "{a} against {b}");
    }
}
