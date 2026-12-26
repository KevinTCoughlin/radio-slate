//! The settings shared with `ShoutKit`, as the CLI and tray use them.

use crate::application::{AudioPlayback, PlaybackService};
use crate::config::{AppConfig, DEFAULT_STATION_URL, FileStore};
use crate::domain::{StationRepository, redact_url};

/// Read `config.json`, saying on stderr if it cannot be used.
pub(super) fn load() -> AppConfig {
    let (config, warning) = FileStore::from_env().load_config_with_warning();
    if let Some(warning) = warning {
        eprintln!("radio-slate: warning: using default settings: {warning}");
    }
    config
}

/// Give `service` the saved volume and equalizer, and select the station to
/// start with. Returns a warning if the chosen station is not in the library.
pub(super) fn apply<R: StationRepository, P: AudioPlayback>(
    config: &AppConfig,
    service: &mut PlaybackService<R, P>,
) -> Option<String> {
    service.set_equalizer_preset(config.equalizer_preset);
    service.set_volume_percent(config.volume_percent);

    // ShoutKit writes the built-in URL into every config file, so it does not
    // mean that the user chose that station over the first in their library.
    let url = config.default_station_url.trim();
    if url != DEFAULT_STATION_URL {
        let chosen = service.list_stations().into_iter().find(|s| s.url == url);
        if let Some(station) = chosen {
            let _ = service.select_station(&station.id);
            return None;
        }
    }
    let _ = service.select_default_station();
    (url != DEFAULT_STATION_URL).then(|| {
        format!(
            "default_station_url '{}' is not in the library; using the first station",
            redact_url(url)
        )
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::apply;
    use crate::{
        application::{AudioPlayback, PlaybackService},
        config::AppConfig,
        core::playback::EqualizerPreset,
        domain::{PlaybackError, Station},
        infrastructure::{InMemoryStationRepository, curl_resolver},
    };

    #[derive(Default)]
    struct SoundPlayer {
        volume: Mutex<Option<u8>>,
        equalizer: Mutex<Option<EqualizerPreset>>,
    }

    impl AudioPlayback for &SoundPlayer {
        fn play_station(&self, _station: &Station) -> Result<(), PlaybackError> {
            Ok(())
        }

        fn stop_playback(&self) -> Result<(), PlaybackError> {
            Ok(())
        }

        fn set_volume_percent(&self, volume_percent: u8) {
            *self.volume.lock().unwrap() = Some(volume_percent);
        }

        fn set_equalizer_preset(&self, preset: EqualizerPreset) {
            *self.equalizer.lock().unwrap() = Some(preset);
        }
    }

    /// The name of the station selected, and the warning.
    fn selected(config: &AppConfig, player: &SoundPlayer) -> (String, Option<String>) {
        let stations = vec![
            Station::new("First", "https://a.test/live", "x").unwrap(),
            Station::new("Second", "https://b.test/live", "x").unwrap(),
            Station::new("KEXP", crate::config::DEFAULT_STATION_URL, "x").unwrap(),
        ];
        let repository = InMemoryStationRepository::with_seed_stations(stations);
        let mut service = PlaybackService::new(repository, player, curl_resolver());
        let warning = apply(config, &mut service);
        let id = service.selected_station().unwrap().station_id().clone();
        (service.preview_station(&id).unwrap().name, warning)
    }

    #[test]
    fn saved_sound_reaches_the_player() {
        let player = SoundPlayer::default();
        let config = AppConfig {
            volume_percent: 35,
            equalizer_preset: EqualizerPreset::Vocal,
            ..AppConfig::default()
        };
        selected(&config, &player);
        assert_eq!(*player.volume.lock().unwrap(), Some(35));
        assert_eq!(
            *player.equalizer.lock().unwrap(),
            Some(EqualizerPreset::Vocal)
        );
    }

    #[test]
    fn default_station_is_the_chosen_one_or_the_first() {
        let player = SoundPlayer::default();
        let choose = |url: &str| AppConfig {
            default_station_url: url.to_owned(),
            ..AppConfig::default()
        };

        assert_eq!(
            selected(&choose("https://b.test/live"), &player),
            ("Second".to_owned(), None)
        );
        // The built-in value is in every saved file, so it is not a choice.
        assert_eq!(
            selected(&AppConfig::default(), &player),
            ("First".to_owned(), None)
        );
        let (name, warning) = selected(&choose("https://gone.test/live"), &player);
        assert_eq!(name, "First");
        assert!(warning.unwrap().contains("gone.test"));
    }
}
