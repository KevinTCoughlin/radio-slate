use radio_slate::{
    application::PlaybackService,
    domain::{PlaybackError, PlaybackState, Station},
    infrastructure::{AudioPlayback, InMemoryStationRepository},
};

/// Keep the station attached to its stream even if the user changes tabs,
/// runs a new search or removes it from the library.
pub struct Player<P: AudioPlayback> {
    pub current: Station,
    equalizer: radio_slate::core::playback::EqualizerPreset,
    volume_percent: u8,
    service: PlaybackService<InMemoryStationRepository, P>,
}

impl<P: AudioPlayback + Default> Player<P> {
    #[cfg(test)]
    pub fn new(station: Station) -> Self {
        Self::with_options(
            station,
            radio_slate::core::playback::EqualizerPreset::default(),
            70,
        )
    }

    pub fn with_options(
        station: Station,
        equalizer: radio_slate::core::playback::EqualizerPreset,
        volume_percent: u8,
    ) -> Self {
        let store = InMemoryStationRepository::with_seed_stations(vec![station.clone()]);
        let service = PlaybackService::new(store, P::default());
        service.set_equalizer_preset(equalizer);
        service.set_volume_percent(volume_percent);
        Self {
            current: station,
            equalizer,
            volume_percent,
            service,
        }
    }

    pub fn set_equalizer(&mut self, preset: radio_slate::core::playback::EqualizerPreset) {
        self.equalizer = preset;
        self.service.set_equalizer_preset(preset);
    }

    /// Returns whether the volume changed.
    pub fn set_volume_percent(&mut self, volume_percent: u8) -> bool {
        let clamped = volume_percent.min(100);
        let changed = self.volume_percent != clamped;
        self.volume_percent = clamped;
        self.service.set_volume_percent(clamped);
        changed
    }

    pub fn state(&self) -> PlaybackState {
        self.service.presentation_state()
    }

    pub fn active(&self) -> bool {
        self.state() != PlaybackState::Stopped
    }

    pub fn current_track_raw(&self) -> Option<String> {
        self.service.current_track_raw()
    }

    pub fn current_track(&self) -> Option<radio_slate::core::metadata::AudioTrackInfo> {
        self.service.current_track()
    }

    pub fn poll(&mut self) -> Option<PlaybackError> {
        self.service.reconcile_playback();
        self.service.take_playback_error()
    }

    pub fn stop(&mut self) -> Result<(), PlaybackError> {
        self.service.stop().map(|_| ())
    }

    pub fn play(&mut self, station: Station) -> Result<(), PlaybackError> {
        if self.current != station {
            self.stop()?;
            *self = Self::with_options(station, self.equalizer, self.volume_percent);
        }
        self.service.select_default_station()?;
        self.service.play_selected().map(|_| ())
    }

    pub fn adjacent(&self, stations: &[Station], forward: bool) -> Option<usize> {
        let count = stations.len();
        if count == 0 {
            return None;
        }
        let index = stations.iter().position(|s| s.url == self.current.url);
        Some(match (index, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(i), true) => (i + 1) % count,
            (Some(i), false) => (i + count - 1) % count,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Starting;
    impl AudioPlayback for Starting {
        fn play_station(&self, _: &Station) -> Result<(), PlaybackError> {
            Ok(())
        }
        fn stop_playback(&self) -> Result<(), PlaybackError> {
            Ok(())
        }
        fn playback_started(&self) -> Option<bool> {
            Some(false)
        }
    }

    #[test]
    fn starts_silent_and_switches_even_between_equal_names() -> anyhow::Result<()> {
        let mut stations = super::super::directory::featured()?;
        stations[1].id = stations[0].id.clone();
        stations[1].name = stations[0].name.clone();
        let mut player = Player::<Starting>::new(stations[0].clone());
        assert!(!player.active());
        assert_eq!(player.adjacent(&[], true), None);
        assert_eq!(player.adjacent(&stations, false), Some(stations.len() - 1));
        player.play(stations[0].clone())?;
        assert!(matches!(player.state(), PlaybackState::Buffering(_)));
        player.play(stations[1].clone())?;
        assert_eq!(player.current.url, stations[1].url);
        assert_eq!(player.adjacent(&stations[..2], true), Some(0));
        player.stop()?;
        assert!(!player.active());
        Ok(())
    }
}
