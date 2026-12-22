#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod artwork;
mod directory;
mod http;
mod login_item;
#[cfg(any(target_os = "macos", windows))]
mod media_controls;
mod player;
mod settings;
mod view;

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, FocusHandle, Global, Image, ImageFormat,
    KeyBinding, ScrollHandle, ScrollStrategy, Task, UniformListScrollHandle, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, prelude::*, px, size,
};
use gpui_component::{
    Root, Theme, ThemeMode,
    input::{InputEvent, InputState},
};
use radio_slate::{
    config::{AppConfig, AppState, FileStore, PopularCache},
    core::{
        metadata::AudioTrackInfo,
        playback::{EqualizerPreset, SleepTimer},
    },
    domain::{PlaybackState, Station, StationRepository},
    infrastructure::{
        HttpAudioPlayer, JsonStationRepository,
        import_export::{export_to_json, export_to_m3u, export_to_path, import_from_path},
        init_tracing,
    },
};
#[cfg(target_os = "linux")]
use radio_slate::{
    infrastructure::{MprisCommand, MprisHandle, spawn_mpris_service},
    ui::quit_signals::{QuitSignals, exit_status},
};

#[cfg(any(target_os = "macos", windows))]
use media_controls::{MediaCommand, SystemMediaControls};
use player::Player;
use settings::{
    BUNDLED_LICENSES, ISSUES_URL, RADIO_BROWSER_URL, REPOSITORY_URL, SPONSORS_URL, SettingsView,
    app_menus,
};

actions!(
    shoutkit,
    [
        OpenSettings,
        OpenAbout,
        OpenLicenses,
        TogglePlayback,
        PreviousStation,
        NextStation,
        ShowDiscover,
        ShowRecent,
        ShowLibrary,
        OpenSourceCode,
        ReportIssue,
        OpenRadioBrowser,
        SupportShoutKit,
        ToggleGlass,
        ToggleTitlebar,
        QuitApp,
    ]
);

#[derive(Clone)]
struct DesktopWindow(WeakEntity<Desktop>);

impl Global for DesktopWindow {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Discover,
    Recent,
    Library,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecentView {
    Stations,
    Tracks,
}

#[derive(Clone)]
enum SearchQuery {
    Name(String),
    Genre(&'static str),
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn merge_stations(base: &mut Vec<Station>, incoming: Vec<Station>) {
    for station in incoming {
        if !base.iter().any(|s| s.url == station.url) {
            base.push(station);
        }
    }
}

enum DirectorySearch {
    Reading(directory::Search),
    Parsing { _task: Task<()> },
}

pub(crate) struct Desktop {
    player: Player<HttpAudioPlayer>,
    state: PlaybackState,
    #[cfg(target_os = "linux")]
    mpris: Option<MprisHandle>,
    #[cfg(any(target_os = "macos", windows))]
    media_controls: Option<SystemMediaControls>,
    tab: Tab,
    path: PathBuf,
    library: Vec<Station>,
    featured: Vec<Station>,
    rows: Vec<Station>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    input: Entity<InputState>,
    search: Option<DirectorySearch>,
    search_query: Option<SearchQuery>,
    search_mirror: usize,
    popular_fetch: Option<DirectorySearch>,
    popular_mirror: usize,
    active_genre: Option<&'static str>,
    recent_view: RecentView,
    settings_view: SettingsView,
    selected_license: usize,
    settings_scroll: ScrollHandle,
    license_scroll: ScrollHandle,
    showing_results: bool,
    message: Option<String>,
    default_artwork: Arc<Image>,
    artwork_manager: artwork::ArtworkManager,
    last_raw_track: Option<String>,
    now_playing: Option<AudioTrackInfo>,
    store: FileStore,
    config: AppConfig,
    app_state: AppState,
    sleep_timer: SleepTimer,
    sleep_minutes: u64,
    sleep_remaining_secs: Option<u64>,
    launch_at_login: bool,
}

impl Desktop {
    fn new(
        path: PathBuf,
        library: Vec<Station>,
        featured: Vec<Station>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Station name"));
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                InputEvent::Change => this.filter(cx),
                _ => {}
            },
        )
        .detach();

        #[cfg(target_os = "linux")]
        let (signals, rx, mpris) = {
            let (tx, rx) = std::sync::mpsc::channel();
            (QuitSignals::install(), rx, spawn_mpris_service(tx))
        };
        #[cfg(any(target_os = "macos", windows))]
        let media_controls = SystemMediaControls::spawn(window);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        #[cfg(target_os = "linux")]
                        if let Some(signal) = signals.received() {
                            this.shutdown();
                            std::process::exit(exit_status(signal));
                        }
                        this.poll_search(cx);
                        this.poll_popular(cx);
                        let (art_changed, slot_freed, evicted) = this.artwork_manager.poll();
                        for image in evicted {
                            image.remove_asset(cx);
                        }
                        if slot_freed {
                            this.prefetch_visible_favicons();
                        }
                        if art_changed {
                            this.sync_media_controls();
                            cx.notify();
                        }
                        if let Some(error) = this.player.poll() {
                            tracing::warn!(%error, "audio player reported error");
                            this.message = Some(error.to_string());
                            cx.notify();
                        }
                        if this.state != this.player.state() {
                            this.sync(cx);
                        }
                        this.sync_track(cx);
                        this.poll_sleep_timer(cx);
                        #[cfg(target_os = "linux")]
                        for command in rx.try_iter() {
                            this.command(command, cx);
                        }
                        #[cfg(any(target_os = "macos", windows))]
                        this.poll_media_controls(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        // Stop even when the platform quits before the window's entities drop.
        cx.on_app_quit(|this, _| {
            this.shutdown();
            async {}
        })
        .detach();

        let store = FileStore::from_env();
        let config = store.load_config_or_default();
        let app_state = store.load_state_or_default();
        let mut featured = featured;
        let cached_popular = if featured.len() > 1 {
            store.load_popular_cache()
        } else {
            None
        };
        let needs_popular_refresh = cached_popular
            .as_ref()
            .is_none_or(|cache| !cache.is_fresh(now_unix_secs()));
        if let Some(cache) = cached_popular {
            merge_stations(&mut featured, cache.stations);
        }
        let popular_fetch = (featured.len() > 1 && needs_popular_refresh)
            .then(|| {
                directory::Search::top_stations(0)
                    .ok()
                    .map(DirectorySearch::Reading)
            })
            .flatten();

        let mut desktop = Self {
            player: Player::with_options(
                featured[0].clone(),
                config.equalizer_preset,
                config.volume_percent,
            ),
            state: PlaybackState::Stopped,
            #[cfg(target_os = "linux")]
            mpris,
            #[cfg(any(target_os = "macos", windows))]
            media_controls,
            tab: Tab::Discover,
            path,
            library,
            rows: featured.clone(),
            featured,
            scroll: UniformListScrollHandle::new(),
            focus,
            input,
            search: None,
            search_query: None,
            search_mirror: 0,
            popular_fetch,
            popular_mirror: 0,
            active_genre: None,
            recent_view: RecentView::Stations,
            settings_view: SettingsView::Main,
            selected_license: 0,
            settings_scroll: ScrollHandle::new(),
            license_scroll: ScrollHandle::new(),
            showing_results: false,
            message: None,
            default_artwork: Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                include_bytes!("../../assets/dial.svg").to_vec(),
            )),
            artwork_manager: artwork::ArtworkManager::default(),
            last_raw_track: None,
            now_playing: None,
            store,
            config,
            app_state,
            sleep_timer: SleepTimer::new(),
            sleep_minutes: 0,
            sleep_remaining_secs: None,
            launch_at_login: login_item::is_enabled(),
        };
        desktop.apply_window_appearance(window);
        desktop.prefetch_visible_favicons();
        desktop
    }

    pub(crate) fn apply_window_appearance(&self, window: &Window) {
        let appearance = if self.config.window_glass {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        };
        window.set_background_appearance(appearance);
        #[cfg(target_os = "macos")]
        window.set_native_titlebar_visibility(!self.config.hide_titlebar);
    }

    pub(crate) fn toggle_window_glass(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.config.window_glass = !self.config.window_glass;
        if let Err(error) = self.store.save_config(&self.config) {
            self.message = Some(format!("Settings save failed. {error}"));
        }
        self.apply_window_appearance(window);
        cx.notify();
    }

    pub(crate) fn toggle_hide_titlebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.config.hide_titlebar = !self.config.hide_titlebar;
        if let Err(error) = self.store.save_config(&self.config) {
            self.message = Some(format!("Settings save failed. {error}"));
        }
        self.apply_window_appearance(window);
        cx.notify();
    }

    fn shutdown(&mut self) {
        self.search = None;
        self.popular_fetch = None;
        self.artwork_manager.cancel_all();
        #[cfg(any(target_os = "macos", windows))]
        if let Some(controls) = &mut self.media_controls {
            controls.detach();
        }
        let _ = self.player.stop();
    }

    fn sync_track(&mut self, cx: &mut Context<Self>) {
        let raw = if self.player.active() {
            self.player.current_track_raw()
        } else {
            None
        };
        if raw == self.last_raw_track {
            return;
        }
        self.last_raw_track = raw;
        let track = if self.player.active() {
            self.player.current_track()
        } else {
            None
        };
        if track == self.now_playing {
            return;
        }
        self.now_playing = track;
        if let Some(track) = &self.now_playing {
            if self
                .app_state
                .record_heard_track(track, &self.player.current.name)
                && let Err(error) = self.store.save_state(&self.app_state)
            {
                self.message = Some(format!("History save failed. {error}"));
            }
            if self.config.fetch_album_artwork {
                self.artwork_manager.request_album_art(track);
            } else {
                self.artwork_manager.clear_album_art();
            }
        } else {
            self.artwork_manager.clear_album_art();
        }
        self.sync_media_controls();
        cx.notify();
    }

    fn poll_sleep_timer(&mut self, cx: &mut Context<Self>) {
        if !self.sleep_timer.is_armed() {
            return;
        }
        let now = Instant::now();
        if self.sleep_timer.poll_expired(now) {
            self.sleep_minutes = 0;
            self.sleep_remaining_secs = None;
            self.set_playing(false, cx);
            return;
        }
        let remaining = self.sleep_timer.remaining(now).map(|d| d.as_secs());
        if remaining != self.sleep_remaining_secs {
            self.sleep_remaining_secs = remaining;
            cx.notify();
        }
    }

    fn cycle_sleep_timer(&mut self, cx: &mut Context<Self>) {
        let next = SleepTimer::next_preset_minutes(self.sleep_minutes);
        self.set_sleep_timer_minutes(next, cx);
    }

    pub(crate) fn set_sleep_timer_minutes(&mut self, minutes: u64, cx: &mut Context<Self>) {
        self.sleep_minutes = minutes;
        if minutes == 0 {
            self.sleep_timer.cancel();
            self.sleep_remaining_secs = None;
        } else {
            let duration = Duration::from_secs(minutes * 60);
            self.sleep_timer.arm(duration, Instant::now());
            self.sleep_remaining_secs = Some(duration.as_secs());
        }
        cx.notify();
    }

    fn restart_active_playback(&mut self) {
        if self.player.active() {
            let station = self.player.current.clone();
            self.message = self.player.play(station).err().map(|e| e.to_string());
        }
    }

    fn cycle_equalizer(&mut self, cx: &mut Context<Self>) {
        let next = self.config.equalizer_preset.next();
        self.set_equalizer_preset(next, cx);
    }

    pub(crate) fn set_equalizer_preset(&mut self, preset: EqualizerPreset, cx: &mut Context<Self>) {
        self.config.equalizer_preset = preset;
        if let Err(error) = self.store.save_config(&self.config) {
            self.message = Some(format!("Settings save failed. {error}"));
        }
        self.player.set_equalizer(preset);
        self.restart_active_playback();
        self.sync(cx);
    }

    pub(crate) fn set_volume_percent(&mut self, volume: u8, cx: &mut Context<Self>) {
        let clamped = volume.min(100);
        self.config.volume_percent = clamped;
        if let Err(error) = self.store.save_config(&self.config) {
            self.message = Some(format!("Settings save failed. {error}"));
        }
        self.player.set_volume_percent(clamped);
        self.restart_active_playback();
        self.sync(cx);
    }

    fn toggle_album_artwork(&mut self, cx: &mut Context<Self>) {
        self.config.fetch_album_artwork = !self.config.fetch_album_artwork;
        if let Err(error) = self.store.save_config(&self.config) {
            self.message = Some(format!("Settings save failed. {error}"));
        }
        if self.config.fetch_album_artwork
            && let Some(track) = &self.now_playing
        {
            self.artwork_manager.request_album_art(track);
        } else {
            self.artwork_manager.clear_album_art();
        }
        self.sync_media_controls();
        cx.notify();
    }

    fn clear_recents(&mut self, cx: &mut Context<Self>) {
        match self.recent_view {
            RecentView::Stations => self.app_state.recent_stations.clear(),
            RecentView::Tracks => self.app_state.heard_tracks.clear(),
        }
        if let Err(error) = self.store.save_state(&self.app_state) {
            self.message = Some(format!("History clear failed. {error}"));
        } else {
            self.message = None;
        }
        if self.tab == Tab::Recent {
            self.filter(cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn clear_all_history(&mut self, cx: &mut Context<Self>) {
        self.app_state.recent_stations.clear();
        self.app_state.heard_tracks.clear();
        if let Err(error) = self.store.save_state(&self.app_state) {
            self.message = Some(format!("History clear failed. {error}"));
        } else {
            self.message = Some("Cleared recent stations and heard tracks.".to_owned());
        }
        if self.tab == Tab::Recent {
            self.filter(cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn toggle_launch_at_login(&mut self, cx: &mut Context<Self>) {
        let next = !self.launch_at_login;
        match login_item::set_enabled(next) {
            Ok(enabled) => {
                self.launch_at_login = enabled;
                self.message = Some(
                    if enabled {
                        "ShoutKit will open at login."
                    } else {
                        "Launch on login disabled."
                    }
                    .to_owned(),
                );
            }
            Err(error) => {
                tracing::warn!(%error, "launch-at-login update failed");
                self.launch_at_login = login_item::is_enabled();
                self.message = Some(format!("Launch on login failed. {error}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn open_settings(
        &mut self,
        view: SettingsView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab = Tab::Settings;
        self.settings_view = view;
        self.launch_at_login = login_item::is_enabled();
        self.message = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn select_license(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < BUNDLED_LICENSES.len() {
            self.selected_license = index;
            cx.notify();
        }
    }

    pub(crate) fn copy_selected_license(&mut self, cx: &mut Context<Self>) {
        let license = BUNDLED_LICENSES
            .get(self.selected_license)
            .unwrap_or(&BUNDLED_LICENSES[0]);
        cx.write_to_clipboard(ClipboardItem::new_string(license.text.to_owned()));
        self.message = Some(format!(
            "Copied {} ({}) license.",
            license.name, license.spdx
        ));
        cx.notify();
    }

    pub(crate) fn copy_library_m3u(&mut self, cx: &mut Context<Self>) {
        let playlist = export_to_m3u(&self.library);
        cx.write_to_clipboard(ClipboardItem::new_string(playlist));
        self.message = Some(format!("Copied {} stations as M3U.", self.library.len()));
        cx.notify();
    }

    pub(crate) fn copy_library_json(&mut self, cx: &mut Context<Self>) {
        match export_to_json(&self.library) {
            Ok(json) => {
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                self.message = Some(format!("Copied {} stations as JSON.", self.library.len()));
            }
            Err(error) => {
                self.message = Some(format!("Export failed. {error}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn copy_data_folder(&mut self, cx: &mut Context<Self>) {
        let target = self
            .store
            .config_dir()
            .map_or_else(|| self.path.clone(), PathBuf::from);
        let label = target.display().to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(label.clone()));
        self.message = Some(format!("Copied path: {label}"));
        cx.notify();
    }

    pub(crate) fn import_library_dialog(&mut self, window: &Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Import Radio Stations")
            .add_filter("Playlists & Backups", &["pls", "m3u", "m3u8", "json"])
            .set_parent(window)
            .pick_file();
        let store_path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let Some(handle) = dialog.await else {
                return;
            };
            let import_path = handle.path().to_path_buf();
            let result = cx
                .background_executor()
                .spawn(async move { import_stations_into_store(&store_path, &import_path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(summary) => {
                        let status = summary.status_message();
                        let added = summary.added;
                        let parsed = summary.parsed;
                        let skipped = summary.skipped;
                        this.library = summary.library;
                        if this.tab == Tab::Library {
                            this.filter(cx);
                        }
                        tracing::info!(added, parsed, skipped, "imported station library file");
                        this.message = Some(status);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "library import failed");
                        this.message = Some(format!("Import failed. {error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn export_library_dialog(&mut self, window: &Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Save Station Library")
            .set_file_name("shoutkit-stations.json")
            .add_filter("JSON Backup", &["json"])
            .add_filter("M3U Playlist", &["m3u", "m3u8"])
            .set_parent(window)
            .save_file();
        let stations = self.library.clone();
        let count = stations.len();
        cx.spawn(async move |this, cx| {
            let Some(handle) = dialog.await else {
                return;
            };
            let export_path = handle.path().to_path_buf();
            let display_name = handle.file_name();
            let result = cx
                .background_executor()
                .spawn(async move { export_to_path(&stations, &export_path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        tracing::info!(count, "exported station library backup");
                        this.message = Some(format!("Saved {count} stations to {display_name}."));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "library backup failed");
                        this.message = Some(format!("Save failed. {error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_heard_track(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(track) = self.app_state.heard_tracks.get(index) else {
            return;
        };
        let label = match &track.artist {
            Some(artist) => format!("{artist} - {}", track.title),
            None => track.title.clone(),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(label.clone()));
        self.message = Some(format!("Copied \"{label}\""));
        cx.notify();
    }

    fn record_recent(&mut self, station: &Station, cx: &mut Context<Self>) {
        self.app_state.record_recent_station(station.clone());
        if let Err(error) = self.store.save_state(&self.app_state) {
            self.message = Some(format!("History save failed. {error}"));
        }
        if self.tab == Tab::Recent {
            self.filter(cx);
        }
    }

    fn prefetch_visible_favicons(&mut self) {
        if let Some(favicon) = self.player.current.favicon.clone() {
            self.artwork_manager.request_station_favicon(&favicon);
        }
        for station in self.rows.iter().take(16) {
            if let Some(favicon) = &station.favicon {
                self.artwork_manager.request_station_favicon(favicon);
            }
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        self.state = self.player.state();
        #[cfg(target_os = "linux")]
        if let Some(mpris) = &self.mpris {
            if self.player.active() {
                mpris.set_playing(&self.player.current.name, &self.player.current.url);
            } else {
                mpris.set_stopped();
            }
        }
        self.sync_media_controls();
        cx.notify();
    }

    fn sync_media_controls(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(controls) = &mut self.media_controls {
            let active = self.player.active();
            let artist = self
                .now_playing
                .as_ref()
                .and_then(|track| track.artist.as_deref());
            let title = self
                .now_playing
                .as_ref()
                .and_then(|track| track.title.as_deref());
            let cover =
                self.artwork_manager
                    .active_album_url()
                    .or(self.player.current.favicon.as_deref());
            controls.sync(active, &self.player.current.name, artist, title, cover);
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    fn poll_media_controls(&mut self, cx: &mut Context<Self>) {
        let commands: Vec<MediaCommand> = self
            .media_controls
            .as_ref()
            .map_or_default(|controls| controls.try_recv().collect());
        let active = self.player.active();
        for command in commands {
            match command {
                MediaCommand::Quit => {
                    self.shutdown();
                    cx.quit();
                }
                MediaCommand::Pause | MediaCommand::Stop if !active => {}
                MediaCommand::Play if active => {}
                MediaCommand::Toggle | MediaCommand::Play => self.toggle(cx),
                MediaCommand::Pause | MediaCommand::Stop => self.set_playing(false, cx),
                MediaCommand::Next => self.step(true, cx),
                MediaCommand::Previous => self.step(false, cx),
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn command(&mut self, command: MprisCommand, cx: &mut Context<Self>) {
        use MprisCommand::*;
        let active = self.player.active();
        match command {
            Quit => cx.quit(),
            Pause | Stop if !active => (),
            Play if active => (),
            Toggle | Play => self.toggle(cx),
            Pause | Stop => self.set_playing(false, cx),
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.set_playing(!self.player.active(), cx);
    }

    fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        let result = if playing {
            let station = self.player.current.clone();
            let res = self.player.play(station.clone());
            if res.is_ok() {
                self.record_recent(&station, cx);
            }
            res
        } else {
            self.last_raw_track = None;
            self.now_playing = None;
            self.artwork_manager.clear_album_art();
            self.player.stop()
        };
        self.message = result.err().map(|e| e.to_string());
        self.sync(cx);
    }

    pub(crate) fn tune(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(station) = self.rows.get(index).cloned() else {
            return;
        };
        self.last_raw_track = None;
        self.now_playing = None;
        self.artwork_manager.clear_album_art();
        if let Some(favicon) = &station.favicon {
            self.artwork_manager.request_station_favicon(favicon);
        }
        let result = self.player.play(station.clone());
        if result.is_ok() {
            self.record_recent(&station, cx);
        }
        self.message = result.err().map(|e| e.to_string());
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        self.sync(cx);
    }

    #[cfg(all(test, any(target_os = "macos", windows)))]
    #[allow(
        dead_code,
        reason = "only used by the separate native-desktop-smoke harness"
    )]
    pub(crate) fn playing(&self) -> bool {
        matches!(self.state, PlaybackState::Playing(_))
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(i) = self.player.adjacent(&self.rows, forward) {
            self.tune(i, cx);
        }
    }

    fn switch(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if tab == Tab::Settings {
            self.open_settings(SettingsView::Main, window, cx);
            return;
        }
        self.tab = tab;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.focus.focus(window, cx);
        self.filter(cx);
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        // Cancel the old request before updating the rows for the new filter.
        self.search = None;
        self.search_query = None;
        self.active_genre = None;
        self.showing_results = false;
        self.message = None;
        let text = self.input.read(cx).value().trim().to_lowercase();
        let source = match self.tab {
            Tab::Discover => &self.featured,
            Tab::Recent => &self.app_state.recent_stations,
            Tab::Library => &self.library,
            Tab::Settings => return,
        };
        self.rows = source
            .iter()
            .filter(|s| {
                s.name.to_lowercase().contains(&text) || s.genre.to_lowercase().contains(&text)
            })
            .cloned()
            .collect();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.prefetch_visible_favicons();
        cx.notify();
    }

    fn select_genre(
        &mut self,
        genre: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        if self.active_genre == genre && (genre.is_none() || self.showing_results) {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        let Some(tag) = genre else {
            self.filter(cx);
            return;
        };
        self.active_genre = Some(tag);
        self.start_directory_query(&SearchQuery::Genre(tag), 0, cx);
    }

    fn set_recent_view(&mut self, view: RecentView, cx: &mut Context<Self>) {
        if self.recent_view == view {
            return;
        }
        self.recent_view = view;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        self.focus.focus(window, cx);
        if self.tab != Tab::Discover || self.search.is_some() {
            return;
        }
        self.active_genre = None;
        self.start_directory_query(&SearchQuery::Name(query), 0, cx);
    }

    fn start_directory_query(
        &mut self,
        query: &SearchQuery,
        mirror_index: usize,
        cx: &mut Context<Self>,
    ) {
        self.showing_results = true;
        self.rows.clear();
        self.message = None;
        self.search_query = Some(query.clone());
        self.search_mirror = mirror_index;
        let started = match query {
            SearchQuery::Name(name) => directory::Search::start(name, mirror_index),
            SearchQuery::Genre(tag) => directory::Search::by_genre(tag, mirror_index),
        };
        match started {
            Ok(search) => {
                self.search = Some(DirectorySearch::Reading(search));
                cx.notify();
            }
            Err(error) => self.finish_search(Err(error), cx),
        }
    }

    fn poll_search(&mut self, cx: &mut Context<Self>) {
        let Some(DirectorySearch::Reading(search)) = &mut self.search else {
            return;
        };
        match search.poll() {
            Ok(None) => {}
            Ok(Some(bytes)) => {
                // Keep JSON decoding off the UI thread. Edits also discard this task's result.
                let task = cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { directory::parse_stations(&bytes) })
                        .await;
                    let _ = this.update(cx, |this, cx| this.finish_search(result, cx));
                });
                self.search = Some(DirectorySearch::Parsing { _task: task });
            }
            Err(error) => self.finish_search(Err(error), cx),
        }
    }

    fn finish_search(&mut self, result: Result<Vec<Station>>, cx: &mut Context<Self>) {
        self.search = None;
        match result {
            Ok(rows) => {
                self.search_query = None;
                self.rows = rows;
                self.prefetch_visible_favicons();
            }
            Err(error) => {
                tracing::warn!(
                    mirror = self.search_mirror,
                    %error,
                    "radio browser request failed"
                );
                let next_mirror = self.search_mirror + 1;
                if next_mirror < directory::MIRROR_COUNT
                    && let Some(query) = self.search_query.clone()
                {
                    self.start_directory_query(&query, next_mirror, cx);
                    return;
                }
                self.search_query = None;
                self.message = Some(
                    "Radio Browser unavailable. Check your connection or firewall and try again."
                        .into(),
                );
            }
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn poll_popular(&mut self, cx: &mut Context<Self>) {
        let Some(DirectorySearch::Reading(search)) = &mut self.popular_fetch else {
            return;
        };
        match search.poll() {
            Ok(None) => {}
            Ok(Some(bytes)) => {
                let task = cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { directory::parse_stations(&bytes) })
                        .await;
                    let _ = this.update(cx, |this, cx| this.finish_popular(result, cx));
                });
                self.popular_fetch = Some(DirectorySearch::Parsing { _task: task });
            }
            Err(_) => {
                self.retry_or_drop_popular();
            }
        }
    }

    fn retry_or_drop_popular(&mut self) {
        let next = self.popular_mirror + 1;
        if next < directory::MIRROR_COUNT
            && let Ok(search) = directory::Search::top_stations(next)
        {
            self.popular_mirror = next;
            self.popular_fetch = Some(DirectorySearch::Reading(search));
        } else {
            self.popular_fetch = None;
        }
    }

    fn finish_popular(&mut self, result: Result<Vec<Station>>, cx: &mut Context<Self>) {
        self.popular_fetch = None;
        let Ok(popular) = result else {
            self.retry_or_drop_popular();
            return;
        };
        if popular.is_empty() {
            return;
        }
        let _ = self.store.save_popular_cache(&PopularCache {
            fetched_unix_secs: now_unix_secs(),
            stations: popular.clone(),
        });
        merge_stations(&mut self.featured, popular);
        if self.tab == Tab::Discover
            && !self.showing_results
            && self.search.is_none()
            && self.input.read(cx).value().trim().is_empty()
        {
            self.rows = self.featured.clone();
            self.prefetch_visible_favicons();
            cx.notify();
        }
    }

    fn save(&mut self, station: Station, cx: &mut Context<Self>) {
        let saved = self.library.iter().any(|s| s.url == station.url);
        match change_library(&self.path, station, !saved) {
            Ok(library) => {
                self.library = library;
                if self.tab == Tab::Library {
                    self.filter(cx);
                }
                self.message = None;
            }
            Err(error) => self.message = Some(format!("Library update failed. {error}")),
        }
        cx.notify();
    }
}

struct LibraryImportSummary {
    library: Vec<Station>,
    parsed: usize,
    added: usize,
    skipped: usize,
}

impl LibraryImportSummary {
    fn status_message(&self) -> String {
        if self.added > 0 {
            if self.skipped > 0 {
                format!(
                    "Imported {} new stations ({} invalid entries skipped).",
                    self.added, self.skipped
                )
            } else {
                format!("Imported {} new stations into Library.", self.added)
            }
        } else if self.parsed > 0 {
            format!(
                "All {} stations from file are already in Library.",
                self.parsed
            )
        } else {
            "No valid stations found in selected file.".to_owned()
        }
    }
}

fn import_stations_into_store(
    store_path: &std::path::Path,
    import_path: &std::path::Path,
) -> Result<LibraryImportSummary> {
    let report = import_from_path(import_path)?;
    let parsed = report.stations.len();
    let skipped = report.skipped.len();
    let mut repo = JsonStationRepository::open(store_path)?;
    let added = repo.add_many(report.stations)?;
    Ok(LibraryImportSummary {
        library: repo.list(),
        parsed,
        added,
        skipped,
    })
}

// Reopen before edits so CLI imports since launch survive a bookmark change.
fn change_library(path: &std::path::Path, station: Station, save: bool) -> Result<Vec<Station>> {
    let mut repo = JsonStationRepository::open(path)?;
    let existing = repo.list().into_iter().find(|s| s.url == station.url);
    match (save, existing) {
        (true, None) => {
            repo.add(station)?;
        }
        (false, Some(entry)) => {
            repo.remove(&entry.id)?;
        }
        _ => {}
    }
    Ok(repo.list())
}

#[allow(
    dead_code,
    reason = "the native-desktop-smoke harness supplies its own entry point"
)]
fn main() -> Result<()> {
    init_tracing(false);
    let path = JsonStationRepository::default_path()?;
    let repo = JsonStationRepository::open(&path)?;
    if let Some(warning) = repo.skipped_warning() {
        eprintln!("{warning}");
    }
    run(path, repo.list(), directory::featured()?, |_, _, _| {});
    Ok(())
}

fn register_menu_actions(cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-q", QuitApp, None),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-q", QuitApp, None),
    ]);

    let update_active = |cx: &mut App, f: fn(&mut Desktop, &mut Window, &mut Context<Desktop>)| {
        let Some(entity) = cx
            .try_global::<DesktopWindow>()
            .and_then(|global| global.0.upgrade())
        else {
            return;
        };
        if let Some(window) = cx.windows().first().copied() {
            let _ = window.update(cx, |_, window, cx| {
                entity.update(cx, |desktop, cx| f(desktop, window, cx));
            });
        }
    };

    cx.on_action(move |_: &OpenSettings, cx| {
        cx.activate(true);
        update_active(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::Main, window, cx);
        });
    });
    cx.on_action(move |_: &OpenAbout, cx| {
        cx.activate(true);
        update_active(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::Main, window, cx);
            desktop.settings_scroll.scroll_to_bottom();
        });
    });
    cx.on_action(move |_: &OpenLicenses, cx| {
        cx.activate(true);
        update_active(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::Licenses, window, cx);
        });
    });
    cx.on_action(move |_: &ShowDiscover, cx| {
        update_active(cx, |desktop, window, cx| {
            desktop.switch(Tab::Discover, window, cx);
        });
    });
    cx.on_action(move |_: &ShowRecent, cx| {
        update_active(cx, |desktop, window, cx| {
            desktop.switch(Tab::Recent, window, cx);
        });
    });
    cx.on_action(move |_: &ShowLibrary, cx| {
        update_active(cx, |desktop, window, cx| {
            desktop.switch(Tab::Library, window, cx);
        });
    });
    cx.on_action(move |_: &TogglePlayback, cx| {
        update_active(cx, |desktop, _, cx| desktop.toggle(cx));
    });
    cx.on_action(move |_: &PreviousStation, cx| {
        update_active(cx, |desktop, _, cx| desktop.step(false, cx));
    });
    cx.on_action(move |_: &NextStation, cx| {
        update_active(cx, |desktop, _, cx| desktop.step(true, cx));
    });
    cx.on_action(move |_: &ToggleGlass, cx| {
        update_active(cx, |desktop, window, cx| {
            desktop.toggle_window_glass(window, cx);
        });
    });
    cx.on_action(move |_: &ToggleTitlebar, cx| {
        update_active(cx, |desktop, window, cx| {
            desktop.toggle_hide_titlebar(window, cx);
        });
    });
    cx.on_action(|_: &OpenSourceCode, cx| cx.open_url(REPOSITORY_URL));
    cx.on_action(|_: &ReportIssue, cx| cx.open_url(ISSUES_URL));
    cx.on_action(|_: &OpenRadioBrowser, cx| cx.open_url(RADIO_BROWSER_URL));
    cx.on_action(|_: &SupportShoutKit, cx| cx.open_url(SPONSORS_URL));
    cx.on_action(|_: &QuitApp, cx| {
        if let Some(entity) = cx
            .try_global::<DesktopWindow>()
            .and_then(|global| global.0.upgrade())
        {
            entity.update(cx, |desktop, _| desktop.shutdown());
        }
        cx.quit();
    });
}

pub(crate) fn run(
    path: PathBuf,
    library: Vec<Station>,
    featured: Vec<Station>,
    on_open: impl FnOnce(Entity<Desktop>, &mut Window, &mut App) + 'static,
) {
    gpui_platform::application()
        .with_assets(view::Icons)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            register_menu_actions(cx);
            cx.set_menus(app_menus());
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(960.), px(666.)), cx);
            let initial_config = FileStore::from_env().load_config_or_default();
            let window_background = if initial_config.window_glass {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::Opaque
            };
            #[cfg(target_os = "linux")]
            let chrome = gpui_component::TitleBar::window_options();
            #[cfg(target_os = "macos")]
            let chrome = WindowOptions {
                titlebar: Some(gpui::TitlebarOptions {
                    title: None,
                    appears_transparent: true,
                    traffic_light_position: Some(gpui::point(px(14.), px(14.))),
                }),
                window_background,
                ..WindowOptions::default()
            };
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let chrome = WindowOptions {
                window_background,
                ..WindowOptions::default()
            };
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(720.), px(510.))),
                    app_id: Some("shoutkit".into()),
                    window_background,
                    ..chrome
                },
                move |window, cx| {
                    window.set_window_title("ShoutKit");
                    let desktop = cx.new(|cx| Desktop::new(path, library, featured, window, cx));
                    cx.set_global(DesktopWindow(desktop.downgrade()));
                    let closing = desktop.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        let _ = closing.update(cx, |this, _| this.shutdown());
                        true
                    });
                    on_open(desktop.clone(), window, cx);
                    cx.new(|cx| Root::new(desktop, window, cx))
                },
            );
            cx.spawn(async move |_| {
                if let Err(error) = opening.await {
                    eprintln!("Could not open ShoutKit: {error:#}");
                    std::process::exit(1);
                }
            })
            .detach();
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bookmark_keeps_other_library_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("stations.json");
        let picks = directory::featured()?;
        change_library(&path, picks[0].clone(), true)?;
        JsonStationRepository::open(&path)?.add(picks[1].clone())?;
        let remaining = change_library(&path, picks[0].clone(), false)?;
        assert!(remaining.contains(&picks[1]));
        assert!(!remaining.contains(&picks[0]));
        assert_eq!(JsonStationRepository::open(&path)?.list(), remaining);
        Ok(())
    }

    #[test]
    fn import_stations_into_store_adds_and_deduplicates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store_path = dir.path().join("stations.json");
        let import_path = dir.path().join("import.m3u");
        std::fs::write(
            &import_path,
            "#EXTM3U\n#EXTINF:-1,Import One\nhttps://example.test/one.mp3\n",
        )?;

        let first = import_stations_into_store(&store_path, &import_path)?;
        assert_eq!(first.parsed, 1);
        assert_eq!(first.added, 1);
        assert_eq!(first.skipped, 0);

        let second = import_stations_into_store(&store_path, &import_path)?;
        assert_eq!(second.parsed, 1);
        assert_eq!(second.added, 0);
        Ok(())
    }
}
