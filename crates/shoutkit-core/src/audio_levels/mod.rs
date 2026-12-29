//! Live audio spectrum analyzer and meter ballistics matching
//! `docs/audio-levels-spec.md` (Version 1, 2026-11-10) in ShoutKit iOS & Android.

use std::f32::consts::TAU;

pub const DEFAULT_BAND_COUNT: usize = 24;
pub const DEFAULT_FRAME_SIZE: usize = 1024;
pub const DEFAULT_MIN_FREQ_HZ: f32 = 40.0;
pub const DEFAULT_MAX_FREQ_HZ: f32 = 16_000.0;
pub const DEFAULT_FLOOR_DB: f32 = -60.0;
pub const DEFAULT_TILT_DB_PER_OCTAVE: f32 = 3.0;
pub const TILT_PIVOT_HZ: f32 = 1000.0;

/// One normalized frame (`0.0..=1.0` per band, lowest frequency first).
#[derive(Debug, Clone, PartialEq)]
pub struct AudioLevels {
    pub bands: Vec<f32>,
}

impl AudioLevels {
    pub fn silent(band_count: usize) -> Self {
        Self {
            bands: vec![0.0; band_count],
        }
    }

    /// Fold `self.bands` into `count` compact groups by taking the maximum in
    /// each group (for mini-player bars).
    pub fn resampled(&self, count: usize) -> Self {
        if count == 0 {
            return Self { bands: Vec::new() };
        }
        if count >= self.bands.len() {
            return self.clone();
        }
        let n = self.bands.len();
        let bands = (0..count)
            .map(|group| {
                let lower = group * n / count;
                let upper = ((group + 1) * n / count).max(lower + 1).min(n);
                self.bands[lower..upper]
                    .iter()
                    .copied()
                    .fold(0.0_f32, f32::max)
            })
            .collect();
        Self { bands }
    }
}

/// Smooth `prev` in place against `raw` using spec ballistics:
/// `next = prev + (raw - prev) * (raw > prev ? 0.7 : 0.18)`.
pub fn smooth_levels_in_place(prev: &mut Vec<f32>, raw: &[f32]) {
    let sanitize = |v: f32| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let len = prev.len().max(raw.len());
    prev.resize(len, 0.0);
    for (i, slot) in prev.iter_mut().enumerate() {
        let p = sanitize(*slot);
        let r = raw.get(i).copied().map_or(0.0, sanitize);
        let coeff = if r > p { 0.7 } else { 0.18 };
        *slot = (p + (r - p) * coeff).clamp(0.0, 1.0);
    }
}

/// Smooth a frame against the previous published frame using spec ballistics:
/// `next = prev + (raw - prev) * (raw > prev ? 0.7 : 0.18)`.
pub fn smooth_levels(prev: &[f32], raw: &[f32]) -> Vec<f32> {
    let mut out = Vec::with_capacity(prev.len().max(raw.len()));
    out.extend_from_slice(prev);
    smooth_levels_in_place(&mut out, raw);
    out
}

/// Display auto-gain reference tracker (`docs/audio-levels-spec.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct AutoGain {
    pub reference: f32,
    last_update_ms: Option<u64>,
}

impl Default for AutoGain {
    fn default() -> Self {
        Self {
            reference: Self::MIN_REFERENCE,
            last_update_ms: None,
        }
    }
}

impl AutoGain {
    pub const MIN_REFERENCE: f32 = 0.3;
    pub const DECAY_PER_SEC: f32 = 0.15;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply_in_place(&mut self, bands: &mut [f32], now_ms: u64) {
        let elapsed_secs = self
            .last_update_ms
            .map_or(0.0, |prev| now_ms.saturating_sub(prev) as f32 / 1000.0);
        // A stale frame must not make the next frame count elapsed time twice.
        self.last_update_ms = Some(self.last_update_ms.map_or(now_ms, |prev| prev.max(now_ms)));
        let sanitize = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let loudest = bands.iter().copied().map(sanitize).fold(0.0_f32, f32::max);
        let base_reference = if self.reference.is_finite() {
            self.reference
        } else {
            Self::MIN_REFERENCE
        };
        self.reference = (base_reference - Self::DECAY_PER_SEC * elapsed_secs)
            .max(loudest)
            .max(Self::MIN_REFERENCE);
        let inv = 1.0 / self.reference;
        for v in bands.iter_mut() {
            *v = (sanitize(*v) * inv).clamp(0.0, 1.0);
        }
    }

    pub fn apply(&mut self, levels: &AudioLevels, now_ms: u64) -> AudioLevels {
        let mut bands = levels.bands.clone();
        self.apply_in_place(&mut bands, now_ms);
        AudioLevels { bands }
    }
}

/// Pure-Rust spectrum analyzer matching `AudioSpectrumAnalyzer` (`vDSP` periodic
/// Hann window, forward complex DFT, log-spaced bands, +3 dB/oct tilt, -60 dB floor).
#[derive(Debug, Clone)]
pub struct AudioSpectrumAnalyzer {
    frame_size: usize,
    band_count: usize,
    min_freq: f32,
    max_freq: f32,
    floor_db: f32,
    window: Vec<f32>,
    twiddles: Vec<(f32, f32)>,
    scratch_real: Vec<f32>,
    scratch_imag: Vec<f32>,
    band_tilts: Vec<f32>,
    cached_sample_rate_bits: Option<u32>,
    band_bins: Vec<(usize, usize)>,
}

impl Default for AudioSpectrumAnalyzer {
    fn default() -> Self {
        Self::new(
            DEFAULT_FRAME_SIZE,
            DEFAULT_BAND_COUNT,
            DEFAULT_MIN_FREQ_HZ,
            DEFAULT_MAX_FREQ_HZ,
            DEFAULT_FLOOR_DB,
            DEFAULT_TILT_DB_PER_OCTAVE,
        )
        .unwrap_or_else(|| unreachable!("default analyzer constants are valid"))
    }
}

impl AudioSpectrumAnalyzer {
    pub fn new(
        frame_size: usize,
        band_count: usize,
        min_freq: f32,
        max_freq: f32,
        floor_db: f32,
        tilt_per_octave: f32,
    ) -> Option<Self> {
        if frame_size < 8
            || !frame_size.is_power_of_two()
            || band_count == 0
            || !min_freq.is_finite()
            || !max_freq.is_finite()
            || !floor_db.is_finite()
            || !tilt_per_octave.is_finite()
            || min_freq <= 0.0
            || max_freq <= min_freq
            || floor_db >= 0.0
        {
            return None;
        }
        let window = (0..frame_size)
            .map(|n| 0.5 - 0.5 * (TAU * n as f32 / frame_size as f32).cos())
            .collect();
        let ratio = max_freq / min_freq;
        if !ratio.is_finite() {
            return None;
        }
        let band_tilts: Vec<f32> = (0..band_count)
            .map(|band| {
                let center = min_freq * ratio.powf((band as f32 + 0.5) / band_count as f32);
                tilt_per_octave * (center / TILT_PIVOT_HZ).log2()
            })
            .collect();
        if !band_tilts.iter().all(|tilt| tilt.is_finite()) {
            return None;
        }
        let mut twiddles = Vec::with_capacity(frame_size.saturating_sub(1));
        let mut len = 2;
        while len <= frame_size {
            let half = len / 2;
            let angle = -TAU / len as f32;
            for k in 0..half {
                twiddles.push((angle * k as f32).sin_cos());
            }
            len <<= 1;
        }
        Some(Self {
            frame_size,
            band_count,
            min_freq,
            max_freq,
            floor_db,
            window,
            twiddles,
            scratch_real: vec![0.0_f32; frame_size],
            scratch_imag: vec![0.0_f32; frame_size],
            band_tilts,
            cached_sample_rate_bits: None,
            band_bins: Vec::new(),
        })
    }

    pub fn levels_for_mono(&mut self, samples: &[f32], sample_rate: f32) -> Option<AudioLevels> {
        if samples.is_empty() || !sample_rate.is_finite() || sample_rate <= 0.0 {
            return None;
        }
        let sr_bits = sample_rate.to_bits();
        if self.cached_sample_rate_bits != Some(sr_bits) {
            self.band_bins = compute_band_bins(
                self.band_count,
                self.frame_size,
                sample_rate,
                self.min_freq,
                self.max_freq,
            );
            self.cached_sample_rate_bits = Some(sr_bits);
        }

        let used = samples.len().min(self.frame_size);
        let start = samples.len() - used;
        for i in 0..used {
            let s = samples[start + i];
            self.scratch_real[i] = if s.is_finite() {
                s * self.window[i]
            } else {
                0.0
            };
        }
        self.scratch_real[used..].fill(0.0);
        self.scratch_imag.fill(0.0);
        fft_radix2(
            &mut self.scratch_real,
            &mut self.scratch_imag,
            &self.twiddles,
        );

        let normalization = 4.0 / self.frame_size as f32;
        let mut bands = Vec::with_capacity(self.band_count);
        for (&(lo, hi), &tilt) in self.band_bins.iter().zip(&self.band_tilts) {
            let mut peak_sq = 0.0_f32;
            let mut peak_bin = lo;
            let mut overflowed = false;
            for bin in lo..hi {
                let r = self.scratch_real[bin];
                let i = self.scratch_imag[bin];
                let norm_sq = r * r + i * i;
                if !norm_sq.is_finite() {
                    overflowed = true;
                    break;
                }
                if norm_sq > peak_sq {
                    peak_sq = norm_sq;
                    peak_bin = bin;
                }
            }
            let peak = if overflowed {
                let mut max_mag = 0.0_f32;
                for bin in lo..hi {
                    let mag = self.scratch_real[bin].hypot(self.scratch_imag[bin]);
                    if mag > max_mag {
                        max_mag = mag;
                    }
                }
                max_mag
            } else if peak_sq > 0.0 {
                self.scratch_real[peak_bin].hypot(self.scratch_imag[peak_bin])
            } else {
                0.0
            };
            let scaled = (peak * normalization).max(f32::MIN_POSITIVE);
            let db = 20.0 * scaled.log10() + tilt;
            bands.push(((db - self.floor_db) / -self.floor_db).clamp(0.0, 1.0));
        }
        Some(AudioLevels { bands })
    }
}

fn compute_band_bins(
    band_count: usize,
    frame_size: usize,
    sample_rate: f32,
    min_freq: f32,
    max_freq: f32,
) -> Vec<(usize, usize)> {
    let nyquist_bin = frame_size / 2;
    let bin_width = sample_rate / frame_size as f32;
    let ratio = max_freq / min_freq;
    let bin_at_edge = |edge: usize| -> usize {
        let freq = min_freq * ratio.powf(edge as f32 / band_count as f32);
        ((freq / bin_width).round() as usize).clamp(1, nyquist_bin)
    };
    let mut ranges = Vec::with_capacity(band_count);
    let mut lower = bin_at_edge(0);
    for band in 0..band_count {
        let start = lower.min(nyquist_bin - 1);
        let end = bin_at_edge(band + 1).max(start + 1).min(nyquist_bin);
        ranges.push((start, end));
        lower = end;
    }
    ranges
}

/// In-place forward radix-2 Cooley-Tukey complex FFT (`real.len()` must be a power of 2).
fn fft_radix2(real: &mut [f32], imag: &mut [f32], twiddles: &[(f32, f32)]) {
    let n = real.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            real.swap(i, j);
            imag.swap(i, j);
        }
    }

    let mut len = 2;
    let mut twiddle_offset = 0;
    while len <= n {
        let half = len / 2;
        let stage_twiddles = &twiddles[twiddle_offset..twiddle_offset + half];
        for start in (0..n).step_by(len) {
            for (k, &(sin_t, cos_t)) in stage_twiddles.iter().enumerate() {
                let a = start + k;
                let b = a + half;
                let tr = real[b] * cos_t - imag[b] * sin_t;
                let ti = real[b] * sin_t + imag[b] * cos_t;
                real[b] = real[a] - tr;
                imag[b] = imag[a] - ti;
                real[a] += tr;
                imag[a] += ti;
            }
        }
        twiddle_offset += half;
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoldenFile {
        tolerance: f32,
        smoothing: SmoothingCase,
        vectors: Vec<VectorCase>,
    }

    #[derive(Deserialize)]
    struct SmoothingCase {
        inputs: Vec<f32>,
        expected: Vec<f32>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct VectorCase {
        name: String,
        sample_rate: f32,
        frames: usize,
        noise_amplitude: f32,
        tones: Vec<Tone>,
        expected: Vec<f32>,
    }

    #[derive(Deserialize)]
    struct Tone {
        frequency: f32,
        amplitude: f32,
    }

    #[test]
    fn matches_all_ios_android_golden_vectors() {
        let raw = include_str!("tests/golden-vectors.json");
        let golden: GoldenFile = serde_json::from_str(raw).unwrap();

        let mut prev = vec![0.0_f32; 1];
        for (&raw_in, &expected) in golden
            .smoothing
            .inputs
            .iter()
            .zip(&golden.smoothing.expected)
        {
            prev = smooth_levels(&prev, &[raw_in]);
            assert!(
                (prev[0] - expected).abs() < 1e-4,
                "smoothing mismatch: got {} expected {}",
                prev[0],
                expected
            );
        }

        let mut analyzer = AudioSpectrumAnalyzer::default();
        for case in &golden.vectors {
            let mut lcg: u32 = 1;
            let mut samples = Vec::with_capacity(case.frames);
            for n in 0..case.frames {
                lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let u = f64::from(lcg) / ((1u64 << 31) as f64) - 1.0;
                let mut sum = f64::from(case.noise_amplitude) * u;
                for tone in &case.tones {
                    let phase = std::f64::consts::TAU * f64::from(tone.frequency) * (n as f64)
                        / f64::from(case.sample_rate);
                    sum += f64::from(tone.amplitude) * phase.sin();
                }
                samples.push(sum as f32);
            }
            let levels = analyzer
                .levels_for_mono(&samples, case.sample_rate)
                .unwrap();
            assert_eq!(levels.bands.len(), case.expected.len(), "{}", case.name);
            for (band, (&got, &want)) in levels.bands.iter().zip(&case.expected).enumerate() {
                assert!(
                    (got - want).abs() <= golden.tolerance,
                    "{} band {band}: got {got}, expected {want}",
                    case.name
                );
            }
        }
    }

    #[test]
    fn resamples_and_auto_gains() {
        let levels = AudioLevels {
            bands: (0..24).map(|i| i as f32 / 24.0).collect(),
        };
        let compact = levels.resampled(6);
        assert_eq!(compact.bands.len(), 6);
        assert!(compact.bands[5] > compact.bands[0]);

        let mut ag = AutoGain::new();
        let scaled = ag.apply(&AudioLevels { bands: vec![0.15] }, 0);
        assert!((scaled.bands[0] - 0.5).abs() < 1e-5);
        assert!(levels.resampled(0).bands.is_empty());
    }

    #[test]
    fn analyzer_rejects_invalid_configs_and_empty_or_invalid_inputs() {
        assert!(AudioSpectrumAnalyzer::new(1000, 24, 40.0, 16_000.0, -60.0, 3.0).is_none());
        assert!(AudioSpectrumAnalyzer::new(1024, 0, 40.0, 16_000.0, -60.0, 3.0).is_none());
        assert!(AudioSpectrumAnalyzer::new(1024, 24, 500.0, 100.0, -60.0, 3.0).is_none());
        let mut analyzer = AudioSpectrumAnalyzer::default();
        assert!(analyzer.levels_for_mono(&[], 44_100.0).is_none());
        assert!(analyzer.levels_for_mono(&[0.0; 1024], 0.0).is_none());
        assert!(analyzer.levels_for_mono(&[0.0; 1024], f32::NAN).is_none());
        assert_eq!(
            analyzer
                .levels_for_mono(&[0.0; 512], 44_100.0)
                .unwrap()
                .bands
                .len(),
            DEFAULT_BAND_COUNT
        );
    }

    #[test]
    fn analyzer_rejects_non_finite_config_parameters() {
        assert!(AudioSpectrumAnalyzer::new(1024, 24, f32::NAN, 16_000.0, -60.0, 3.0).is_none());
        assert!(AudioSpectrumAnalyzer::new(1024, 24, 40.0, f32::NAN, -60.0, 3.0).is_none());
        assert!(AudioSpectrumAnalyzer::new(1024, 24, 40.0, f32::INFINITY, -60.0, 3.0).is_none());
        assert!(AudioSpectrumAnalyzer::new(1024, 24, 40.0, 16_000.0, f32::NAN, 3.0).is_none());
        assert!(
            AudioSpectrumAnalyzer::new(1024, 24, 40.0, 16_000.0, f32::NEG_INFINITY, 3.0).is_none()
        );
        assert!(AudioSpectrumAnalyzer::new(1024, 24, 40.0, 16_000.0, -60.0, f32::NAN).is_none());
        assert!(
            AudioSpectrumAnalyzer::new(1024, 24, 40.0, 16_000.0, -60.0, f32::INFINITY).is_none()
        );
    }

    #[test]
    fn auto_gain_does_not_count_elapsed_time_twice_after_a_stale_frame() {
        let mut ag = AutoGain::new();
        let loud = AudioLevels { bands: vec![1.0] };
        let quiet = AudioLevels { bands: vec![0.5] };
        ag.apply(&loud, 1_000);
        let current = ag.apply(&quiet, 2_000);
        assert_eq!(ag.apply(&quiet, 1_500), current);
        assert_eq!(ag.apply(&quiet, 2_000), current);

        let later = ag.apply(&quiet, 3_000);
        assert!((later.bands[0] - 0.5 / 0.7).abs() < 1e-5);
    }

    #[test]
    fn auto_gain_sanitizes_non_finite_bands_without_poisoning_reference() {
        let mut ag = AutoGain::new();
        let bad = ag.apply(
            &AudioLevels {
                bands: vec![f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 0.15],
            },
            0,
        );
        assert!(
            bad.bands
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        );
        assert_eq!(bad.bands[0], 0.0);
        assert_eq!(bad.bands[1], 0.0);
        assert_eq!(bad.bands[2], 0.0);
        assert!((bad.bands[3] - 0.5).abs() < 1e-5);
        assert!(ag.reference.is_finite());

        // Subsequent normal frames must still scale normally instead of collapsing to 0.
        let next = ag.apply(&AudioLevels { bands: vec![0.15] }, 100);
        assert!((next.bands[0] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn auto_gain_clamps_overrange_finite_bands_without_suppressing_later_frames() {
        let mut ag = AutoGain::new();
        let loud = ag.apply(
            &AudioLevels {
                bands: vec![10.0, f32::MAX, 0.5],
            },
            0,
        );
        assert_eq!(loud.bands, vec![1.0, 1.0, 0.5]);
        assert_eq!(ag.reference, 1.0);

        let later = ag.apply(&AudioLevels { bands: vec![0.15] }, 5_000);
        assert_eq!(ag.reference, AutoGain::MIN_REFERENCE);
        assert!((later.bands[0] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn smooth_levels_sanitizes_non_finite_and_out_of_range_inputs() {
        let smoothed = smooth_levels(
            &[0.5, f32::NAN, f32::INFINITY, -1.0],
            &[f32::NAN, 0.5, f32::NEG_INFINITY, f32::MAX],
        );
        assert_eq!(smoothed.len(), 4);
        assert!(
            smoothed
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
            "smoothed levels must stay finite in 0..=1: {smoothed:?}"
        );
        // A poisoned prev frame must recover on the next valid raw frame.
        let recovered = smooth_levels(&[f32::NAN, f32::INFINITY], &[0.5, 0.5]);
        assert!((recovered[0] - 0.35).abs() < 1e-5);
        assert!((recovered[1] - 0.35).abs() < 1e-5);
    }

    #[test]
    fn analyzer_rejects_overflowing_frequency_ratio_and_tilt() {
        assert!(AudioSpectrumAnalyzer::new(1024, 24, 1e-30, 1e30, -60.0, 0.0).is_none());
        assert!(AudioSpectrumAnalyzer::new(1024, 24, 40.0, 16_000.0, -60.0, f32::MAX).is_none());
    }

    #[test]
    fn analyzer_isolates_single_non_finite_pcm_samples() {
        let mut analyzer = AudioSpectrumAnalyzer::default();
        let mut samples: Vec<f32> = (0..1024)
            .map(|n| (TAU * 1000.0 * n as f32 / 44_100.0).sin() * 0.5)
            .collect();
        samples[0] = f32::INFINITY;
        samples[512] = f32::NAN;
        let levels = analyzer.levels_for_mono(&samples, 44_100.0).unwrap();
        assert_eq!(levels.bands.len(), DEFAULT_BAND_COUNT);
        assert!(
            levels
                .bands
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        );
        assert!(
            levels.bands.iter().any(|&v| v > 0.3),
            "1 kHz tone should survive isolated non-finite samples: {:?}",
            levels.bands
        );
    }
}
