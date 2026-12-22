//! Pure band-level math for equalizer presets, ported from ShoutKit iOS's
//! `EqualizerCurves.swift` / Android's `EqualizerCurves.kt`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqualizerPreset {
    #[default]
    Normal,
    BassBoost,
    Vocal,
    Treble,
}

impl EqualizerPreset {
    pub const ALL: [Self; 4] = [Self::Normal, Self::BassBoost, Self::Vocal, Self::Treble];

    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Normal => Self::BassBoost,
            Self::BassBoost => Self::Vocal,
            Self::Vocal => Self::Treble,
            Self::Treble => Self::Normal,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Flat",
            Self::BassBoost => "Bass",
            Self::Vocal => "Vocal",
            Self::Treble => "Treble",
        }
    }

    fn curve(self) -> Option<fn(f32) -> f32> {
        match self {
            Self::Normal => None,
            Self::BassBoost => Some(|pos| if pos < 0.35 { 0.85 } else { 0.5 }),
            Self::Vocal => Some(|pos| {
                if (0.25..=0.75).contains(&pos) {
                    0.8
                } else {
                    0.45
                }
            }),
            Self::Treble => Some(|pos| if pos > 0.65 { 0.85 } else { 0.5 }),
        }
    }
}

/// Map `preset` onto `band_count` bands within `[min_gain, max_gain]` dB.
pub fn band_levels(
    preset: EqualizerPreset,
    band_count: usize,
    min_gain: f32,
    max_gain: f32,
) -> Vec<f32> {
    if band_count == 0 {
        return Vec::new();
    }
    let Some(curve) = preset.curve() else {
        return vec![0.0; band_count];
    };
    let range = max_gain - min_gain;
    let denominator = band_count.saturating_sub(1).max(1) as f32;
    (0..band_count)
        .map(|band| {
            let position = band as f32 / denominator;
            (min_gain + range * curve(position)).clamp(min_gain, max_gain)
        })
        .collect()
}

/// Center frequencies (Hz) for the 5-band desktop equalizer filter.
const BAND_FREQUENCIES_HZ: [u32; 5] = [60, 230, 910, 3600, 14000];

/// Build an `mpv` `--af` lavfi equalizer filter string for `preset`, or `None`
/// for [`EqualizerPreset::Normal`] so flat playback carries no filter overhead.
pub fn mpv_audio_filter(preset: EqualizerPreset) -> Option<String> {
    if preset == EqualizerPreset::Normal {
        return None;
    }
    let gains = band_levels(preset, BAND_FREQUENCIES_HZ.len(), -6.0, 6.0);
    let stages: Vec<String> = BAND_FREQUENCIES_HZ
        .iter()
        .zip(gains)
        .map(|(freq, gain)| format!("equalizer=f={freq}:t=o:w=2:g={gain:.1}"))
        .collect();
    Some(format!("lavfi=[{}]", stages.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_preset_is_flat_zero_db() {
        assert_eq!(
            band_levels(EqualizerPreset::Normal, 5, -12.0, 12.0),
            vec![0.0; 5]
        );
        assert!(band_levels(EqualizerPreset::BassBoost, 0, -12.0, 12.0).is_empty());
        assert_eq!(mpv_audio_filter(EqualizerPreset::Normal), None);
        assert!(
            mpv_audio_filter(EqualizerPreset::BassBoost)
                .unwrap()
                .starts_with("lavfi=[equalizer=f=60:")
        );
    }

    #[test]
    fn presets_stay_within_supported_gain_window() {
        for preset in [
            EqualizerPreset::BassBoost,
            EqualizerPreset::Vocal,
            EqualizerPreset::Treble,
        ] {
            let gains = band_levels(preset, 5, -12.0, 12.0);
            assert_eq!(gains.len(), 5);
            assert!(gains.iter().all(|g| (-12.0..=12.0).contains(g)));
        }
        let bass = band_levels(EqualizerPreset::BassBoost, 5, -12.0, 12.0);
        assert!(bass[0] > bass[4]);
        let treble = band_levels(EqualizerPreset::Treble, 5, -12.0, 12.0);
        assert!(treble[4] > treble[0]);
    }
}
