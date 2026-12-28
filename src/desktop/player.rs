use radio_slate::{
    application::{AudioPlayback, PlaybackService},
    domain::{PlaybackError, PlaybackState, Station},
    infrastructure::{InMemoryStationRepository, curl_resolver},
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
        let service = PlaybackService::new(store, P::default(), curl_resolver());
        service.allow_live_sound();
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

    pub fn set_volume_percent(&mut self, volume_percent: u8) {
        self.volume_percent = volume_percent.min(100);
        self.service.set_volume_percent(self.volume_percent);
    }

    /// Whether the station is on but its player did not take the latest
    /// equalizer or volume. mpv takes them while it plays; ffplay cannot.
    pub fn needs_restart_for_sound(&self) -> bool {
        self.active() && !self.service.sound_is_current()
    }

    pub fn state(&self) -> PlaybackState {
        self.service.presentation_state()
    }

    pub fn active(&self) -> bool {
        self.service.playback_state_ref() != &PlaybackState::Stopped
    }

    pub fn track_revision(&self) -> u64 {
        self.service.current_track_revision()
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
            self.service
                .repository_mut()
                .set_stations(vec![station.clone()]);
            self.current = station;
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

    /// Takes sound changes while it runs if `LIVE`, like mpv and unlike ffplay.
    #[derive(Default)]
    struct Running<const LIVE: bool> {
        volume: std::cell::Cell<u8>,
        started_with: std::cell::Cell<Option<u8>>,
    }
    impl<const LIVE: bool> AudioPlayback for Running<LIVE> {
        fn play_station(&self, _: &Station) -> Result<(), PlaybackError> {
            self.started_with.set(Some(self.volume.get()));
            Ok(())
        }
        fn stop_playback(&self) -> Result<(), PlaybackError> {
            self.started_with.set(None);
            Ok(())
        }
        fn set_volume_percent(&self, volume: u8) {
            self.volume.set(volume);
        }
        fn sound_is_current(&self) -> bool {
            LIVE || self
                .started_with
                .get()
                .is_none_or(|volume| volume == self.volume.get())
        }
    }

    #[test]
    fn only_a_player_that_missed_a_sound_change_needs_a_restart() -> anyhow::Result<()> {
        let station = super::super::directory::featured()?.remove(0);

        let mut live = Player::<Running<true>>::new(station.clone());
        live.play(station.clone())?;
        live.set_volume_percent(10);
        assert!(!live.needs_restart_for_sound());

        let mut fixed = Player::<Running<false>>::new(station.clone());
        fixed.set_volume_percent(20);
        assert!(!fixed.needs_restart_for_sound(), "nothing is playing");
        fixed.play(station.clone())?;
        assert!(!fixed.needs_restart_for_sound());
        fixed.set_volume_percent(10);
        assert!(fixed.needs_restart_for_sound());
        fixed.set_volume_percent(20);
        assert!(!fixed.needs_restart_for_sound(), "back where it was");
        fixed.set_volume_percent(10);
        fixed.play(station)?;
        assert!(!fixed.needs_restart_for_sound(), "the restart applied it");
        Ok(())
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
