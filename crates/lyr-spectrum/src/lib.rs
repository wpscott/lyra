//! Turns a stream of audio samples into band levels a spectrum can draw.
//!
//! No dependencies: the FFT is a small radix-2 transform, which is enough for
//! 64 bands at 60 Hz. The analyser owns a ring buffer so callers only push
//! frames; the audio thread never allocates after construction.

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
    bands: Vec<f32>,
    ranges: Vec<(usize, usize)>,
    /// How much of the previous level survives one tick, once a band is louder.
    release: f32,
}

const LOW_HZ: f32 = 30.0;
const HIGH_HZ: f32 = 16_000.0;
const FLOOR_DB: f32 = -80.0;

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
            bands: vec![0.0; band_count.max(1)],
            ranges: Vec::new(),
            release: 0.82,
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

    /// Analyse the window and update the bands. Safe to call at the frame rate
    /// Analyse the window and update the bands. Safe to call at the frame rate
    /// even when no audio arrived: the levels decay instead of sticking.
    pub fn tick(&mut self) {
        if !self.pending || self.filled < self.size {
            // No new audio, or not enough yet: let the bands fall rather
            // than freeze on a stale window.
            self.pending = false;
            self.decay();
            return;
        }
        self.pending = false;

        // Oldest sample first, so a Hann window lands in time order.
        for i in 0..self.size {
            let index = (self.position + i) % self.size;
            self.re[i] = self.ring[index] * self.window[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im);

        let scale = 2.0 / self.size as f32;
        for (band, (start, end)) in self.bands.iter_mut().zip(&self.ranges) {
            let mut peak: f32 = 0.0;
            for bin in *start..*end {
                let magnitude =
                    (self.re[bin] * self.re[bin] + self.im[bin] * self.im[bin]).sqrt() * scale;
                peak = peak.max(magnitude);
            }
            let level = to_level(peak);
            // Rise immediately, fall slowly: a bar should jump on a kick and
            // settle over a few frames.
            *band = if level > *band {
                level
            } else {
                *band * self.release + level * (1.0 - self.release)
            };
        }
    }

    fn decay(&mut self) {
        for band in &mut self.bands {
            *band *= self.release;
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
    fn a_sine_lands_in_its_band() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(440.0, 8192, 48_000.0), 1);
        analyzer.tick();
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
        analyzer.tick();
        let bass = loudest(&analyzer);

        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(6000.0, 8192, 48_000.0), 1);
        analyzer.tick();
        let treble = loudest(&analyzer);
        assert!(bass < treble, "{bass} then {treble}");
    }

    #[test]
    fn silence_floors_every_band() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&vec![0.0; 8192], 1);
        analyzer.tick();
        assert!(analyzer.peak() == 0.0);
    }

    #[test]
    fn levels_decay_when_the_audio_stops() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(440.0, 8192, 48_000.0), 1);
        analyzer.tick();
        let loud = analyzer.peak();
        for _ in 0..8 {
            analyzer.tick();
        }
        let quiet = analyzer.peak();
        assert!(quiet < loud * 0.5, "{loud} then {quiet}");
        assert!(quiet > 0.0, "decay leaves something on screen");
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
        analyzer.tick();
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
    fn a_short_push_does_not_report_energy() {
        let mut analyzer = Analyzer::new(48_000.0, 2048, 64);
        analyzer.push(&sine(440.0, 64, 48_000.0), 1);
        analyzer.tick();
        assert_eq!(analyzer.peak(), 0.0);
    }

    #[test]
    fn planar_stereo_matches_the_interleaved_path() {
        let mono = sine(440.0, 8192, 48_000.0);
        let mut planar = Analyzer::new(48_000.0, 2048, 64);
        planar.push_planar(&mono, &mono);
        planar.tick();

        let mut interleaved = Analyzer::new(48_000.0, 2048, 64);
        interleaved.push(&mono, 1);
        interleaved.tick();

        let (a, b) = (planar.peak(), interleaved.peak());
        assert!((a - b).abs() < 0.01, "{a} against {b}");
    }
}
