//! Native OS media controls and Now Playing metadata integration via `souvlaki`.
//!
//! Used on macOS (Now Playing / Control Center / media keys) and Windows
//! (System Media Transport Controls); Linux continues to use the dedicated
//! MPRIS D-Bus service.

#![cfg(any(target_os = "macos", windows))]

use std::{ffi::c_void, sync::mpsc};

use gpui::Window;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NowPlayingFields<'a> {
    title: &'a str,
    artist: &'a str,
    album: Option<&'a str>,
    cover_url: Option<&'a str>,
}

fn map_event(event: &MediaControlEvent) -> Option<MediaCommand> {
    match event {
        MediaControlEvent::Play => Some(MediaCommand::Play),
        MediaControlEvent::Pause => Some(MediaCommand::Pause),
        MediaControlEvent::Toggle => Some(MediaCommand::Toggle),
        MediaControlEvent::Next => Some(MediaCommand::Next),
        MediaControlEvent::Previous => Some(MediaCommand::Previous),
        MediaControlEvent::Stop => Some(MediaCommand::Stop),
        MediaControlEvent::Quit => Some(MediaCommand::Quit),
        _ => None,
    }
}

fn build_metadata_fields<'a>(
    station_name: &'a str,
    track_artist: Option<&'a str>,
    track_title: Option<&'a str>,
    cover_url: Option<&'a str>,
) -> NowPlayingFields<'a> {
    let clean_title = track_title.map(str::trim).filter(|s| !s.is_empty());
    let clean_artist = track_artist.map(str::trim).filter(|s| !s.is_empty());
    match clean_title {
        Some(title) => NowPlayingFields {
            title,
            artist: clean_artist.unwrap_or(station_name),
            album: Some(station_name),
            cover_url,
        },
        None => NowPlayingFields {
            title: station_name,
            artist: "Live Radio",
            album: None,
            cover_url,
        },
    }
}

#[cfg(windows)]
fn window_hwnd(window: &Window) -> Option<*mut c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => {
            Some(std::ptr::without_provenance_mut(win32.hwnd.get() as usize))
        }
        _ => None,
    }
}

#[cfg(not(windows))]
fn window_hwnd(_window: &Window) -> Option<*mut c_void> {
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LastMediaSync {
    active: bool,
    station_name: String,
    track_artist: Option<String>,
    track_title: Option<String>,
    cover_url: Option<String>,
}

impl LastMediaSync {
    fn matches(
        &self,
        active: bool,
        station_name: &str,
        track_artist: Option<&str>,
        track_title: Option<&str>,
        cover_url: Option<&str>,
    ) -> bool {
        self.active == active
            && self.station_name == station_name
            && self.track_artist.as_deref() == track_artist
            && self.track_title.as_deref() == track_title
            && self.cover_url.as_deref() == cover_url
    }
}

pub(crate) struct SystemMediaControls {
    controls: MediaControls,
    rx: mpsc::Receiver<MediaCommand>,
    last_sync: Option<LastMediaSync>,
}

impl SystemMediaControls {
    /// Register OS media transport controls and bind remote command handlers.
    pub(crate) fn spawn(window: &Window) -> Option<Self> {
        let hwnd = window_hwnd(window);
        if cfg!(windows) && hwnd.is_none() {
            tracing::warn!("skipping Windows media controls: window HWND unavailable");
            return None;
        }
        let config = PlatformConfig {
            display_name: "ShoutKit",
            dbus_name: "shoutkit",
            hwnd,
        };
        let mut controls = match MediaControls::new(config) {
            Ok(controls) => controls,
            Err(error) => {
                tracing::warn!(%error, "system media controls unavailable");
                return None;
            }
        };
        let (tx, rx) = mpsc::channel();
        if let Err(error) = controls.attach(move |event| {
            if let Some(command) = map_event(&event) {
                let _ = tx.send(command);
            }
        }) {
            tracing::warn!(%error, "failed to attach system media command handler");
            return None;
        }
        tracing::debug!("initialized native OS media controls");
        Some(Self {
            controls,
            rx,
            last_sync: None,
        })
    }

    pub(crate) fn try_recv(&self) -> impl Iterator<Item = MediaCommand> + '_ {
        self.rx.try_iter()
    }

    pub(crate) fn sync(
        &mut self,
        active: bool,
        station_name: &str,
        track_artist: Option<&str>,
        track_title: Option<&str>,
        cover_url: Option<&str>,
    ) {
        if self.last_sync.as_ref().is_some_and(|last| {
            last.matches(active, station_name, track_artist, track_title, cover_url)
        }) {
            return;
        }
        let playback = if active {
            MediaPlayback::Playing { progress: None }
        } else {
            MediaPlayback::Stopped
        };
        if let Err(error) = self.controls.set_playback(playback) {
            tracing::debug!(%error, "failed to update OS playback status");
        }
        let metadata = if active {
            let fields = build_metadata_fields(station_name, track_artist, track_title, cover_url);
            MediaMetadata {
                title: Some(fields.title),
                artist: Some(fields.artist),
                album: fields.album,
                cover_url: fields.cover_url,
                duration: None,
            }
        } else {
            MediaMetadata::default()
        };
        if let Err(error) = self.controls.set_metadata(metadata) {
            tracing::debug!(%error, "failed to update OS media metadata");
        }
        self.last_sync = Some(LastMediaSync {
            active,
            station_name: station_name.to_owned(),
            track_artist: track_artist.map(str::to_owned),
            track_title: track_title.map(str::to_owned),
            cover_url: cover_url.map(str::to_owned),
        });
    }

    pub(crate) fn detach(&mut self) {
        self.last_sync = None;
        let _ = self.controls.set_playback(MediaPlayback::Stopped);
        let _ = self.controls.detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_supported_media_control_events() {
        assert_eq!(
            map_event(&MediaControlEvent::Play),
            Some(MediaCommand::Play)
        );
        assert_eq!(
            map_event(&MediaControlEvent::Pause),
            Some(MediaCommand::Pause)
        );
        assert_eq!(
            map_event(&MediaControlEvent::Toggle),
            Some(MediaCommand::Toggle)
        );
        assert_eq!(
            map_event(&MediaControlEvent::Next),
            Some(MediaCommand::Next)
        );
        assert_eq!(
            map_event(&MediaControlEvent::Previous),
            Some(MediaCommand::Previous)
        );
        assert_eq!(
            map_event(&MediaControlEvent::Stop),
            Some(MediaCommand::Stop)
        );
        assert_eq!(
            map_event(&MediaControlEvent::Quit),
            Some(MediaCommand::Quit)
        );
        assert_eq!(map_event(&MediaControlEvent::Raise), None);
    }

    #[test]
    fn builds_now_playing_metadata_for_track_and_station_fallback() {
        let track = build_metadata_fields(
            "Radio Paradise",
            Some("Khruangbin"),
            Some("Time (You and I)"),
            Some("https://example.test/art.jpg"),
        );
        assert_eq!(track.title, "Time (You and I)");
        assert_eq!(track.artist, "Khruangbin");
        assert_eq!(track.album, Some("Radio Paradise"));
        assert_eq!(track.cover_url, Some("https://example.test/art.jpg"));

        let fallback = build_metadata_fields("KEXP", Some("  "), None, None);
        assert_eq!(fallback.title, "KEXP");
        assert_eq!(fallback.artist, "Live Radio");
        assert_eq!(fallback.album, None);
        assert_eq!(fallback.cover_url, None);
    }
}
