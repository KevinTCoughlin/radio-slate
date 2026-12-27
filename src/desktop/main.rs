#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod appearance;
mod artwork;
mod directory;
mod discover;
mod http;
mod library;
mod login_item;
#[cfg(any(target_os = "macos", windows))]
mod media_controls;
mod playback;
mod player;
pub(crate) mod settings;
mod support;
pub(crate) mod updater;
mod updates;
mod view;
pub(crate) mod window;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;
use gpui::{
    ClipboardItem, Context, Entity, FocusHandle, Image, ImageFormat, ScrollHandle, ScrollStrategy,
    UniformListScrollHandle, Window, actions, prelude::*,
};
use gpui_component::{
    input::{InputEvent, InputState},
    slider::{SliderEvent, SliderState},
};
#[cfg(target_os = "linux")]
use radio_slate::infrastructure::{MprisHandle, spawn_mpris_service};
#[cfg(unix)]
use radio_slate::ui::quit_signals::{QuitSignals, exit_status};
use radio_slate::{
    application::{
        AlertAction, DisplayableAlert, HistoryScope, PLAYER_DOWNLOAD_URL,
        audio_backend_install_command,
    },
    config::{AppConfig, AppState, AppearanceMode, FileStore},
    core::{metadata::AudioTrackInfo, playback::SleepTimer},
    domain::{PlaybackState, Station, sanitize_diagnostic_text},
    infrastructure::{
        HttpAudioPlayer, JsonStationRepository, UpdateCheckState, detect_audio_backends,
        has_audio_player, init_tracing,
    },
};

use appearance::{apply_theme, is_dark_appearance, resolve_is_dark};
use discover::{DirectorySearch, SavedSearch, SearchQuery, merge_stations, now_unix_secs};
use library::open_library;
#[cfg(any(target_os = "macos", windows))]
use media_controls::SystemMediaControls;
use playback::{QUIET_VOLUME, slider_percent};
use player::Player;
use settings::{BUNDLED_LICENSES, SettingsView};
use updates::UpdateFetch;
use window::run;

actions!(
    shoutkit,
    [
        OpenSettings,
        OpenAbout,
        OpenLicenses,
        CheckForUpdates,
        HideApp,
        HideOtherApps,
        ShowAllApps,
        MinimizeWindow,
        ZoomWindow,
        CloseWindow,
        RevealLogFile,
        ExportDiagnostics,
        TogglePlayback,
        PreviousStation,
        NextStation,
        ToggleSaved,
        ShowDiscover,
        ShowNowPlaying,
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    NowPlaying,
    Discover,
    Library,
    Recent,
    Settings,
}

impl Tab {
    fn search_hint(self) -> &'static str {
        match self {
            Self::Discover | Self::NowPlaying | Self::Settings => "Search Radio Browser stations",
            Self::Recent => "Filter recent stations",
            Self::Library => "Filter saved stations",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RailScope {
    Saved,
    Recent,
    Picks,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecentView {
    Stations,
    Tracks,
}

fn station_count(count: usize) -> String {
    format!("{count} station{}", if count == 1 { "" } else { "s" })
}

/// How long a passing notice stays up.
const TOAST_TIME: Duration = Duration::from_secs(4);
/// Long enough to press Undo.
const UNDO_TIME: Duration = Duration::from_secs(8);
/// A passing notice drawn over the page, so it never moves what is under it.
struct Toast {
    message: String,
    until: Instant,
    /// A library entry just removed and where it was, to put back on Undo.
    removed: Option<(usize, Station)>,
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
    /// Stations shown in the persistent left rail.
    rail_scope: RailScope,
    rail_rows: Vec<Station>,
    rail_input: Entity<InputState>,
    rail_scroll: UniformListScrollHandle,
    rail_list_focus: FocusHandle,
    rail_cursor: usize,
    station_meta: HashMap<String, directory::StationMeta>,
    /// The list the current station was chosen from, which Previous and Next
    /// follow whatever is on screen.
    play_queue: Vec<Station>,
    saved_search: Option<SavedSearch>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    /// The station or track list, which is one Tab stop with a row cursor.
    list_focus: FocusHandle,
    list_cursor: usize,
    /// Cancel, in a question about deleting something.
    cancel_focus: FocusHandle,
    input: Entity<InputState>,
    volume: Entity<SliderState>,
    audible_volume: u8,
    sound_change_due: Option<Instant>,
    search: Option<DirectorySearch>,
    search_query: Option<SearchQuery>,
    last_failed_query: Option<SearchQuery>,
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
    alert: Option<DisplayableAlert>,
    toast: Option<Toast>,
    last_error: Option<String>,
    default_artwork: Arc<Image>,
    artwork_manager: artwork::ArtworkManager,
    last_raw_track: Option<String>,
    now_playing: Option<AudioTrackInfo>,
    store: FileStore,
    config: AppConfig,
    app_state: AppState,
    is_dark: bool,
    sleep_timer: SleepTimer,
    sleep_minutes: u64,
    sleep_remaining_secs: Option<u64>,
    launch_at_login: bool,
    /// Which players were found when Diagnostics opened.
    player_label: String,
    update_state: UpdateCheckState,
    /// Set when a check finds a newer version.
    install_support: updater::InstallSupport,
    update_fetch: Option<UpdateFetch>,
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.shutdown();
    }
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
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(Tab::Discover.search_hint()));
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
        let rail_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter stations…"));
        cx.subscribe_in(
            &rail_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.submit_rail(window, cx),
                InputEvent::Change => this.refresh_rail_rows(cx),
                _ => {}
            },
        )
        .detach();

        cx.observe_window_appearance(window, |this, window, cx| {
            if this.config.appearance == AppearanceMode::System {
                let next_dark = is_dark_appearance(window.appearance());
                if this.is_dark != next_dark {
                    this.is_dark = next_dark;
                    apply_theme(next_dark, Some(window), cx);
                    cx.notify();
                }
            }
        })
        .detach();

        #[cfg(target_os = "linux")]
        let (rx, mpris) = {
            let (tx, rx) = std::sync::mpsc::channel();
            (rx, spawn_mpris_service(tx))
        };
        #[cfg(unix)]
        let signals = QuitSignals::install();
        #[cfg(any(target_os = "macos", windows))]
        let media_controls = SystemMediaControls::spawn(window);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        #[cfg(unix)]
                        if let Some(signal) = signals.received() {
                            this.shutdown();
                            std::process::exit(exit_status(signal));
                        }
                        this.poll_search(cx);
                        this.poll_popular(cx);
                        this.poll_updates(cx);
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
                            this.record_playback_error(&error);
                            cx.notify();
                        }
                        if this.state != this.player.state() {
                            this.sync(cx);
                        }
                        this.sync_track(cx);
                        this.poll_sleep_timer(cx);
                        this.poll_sound_change(cx);
                        this.poll_toast(cx);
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
        // The control with the focus can go away: a tab changes, a question is
        // answered, a list empties. Without this, no key would reach us again.
        cx.on_focus_lost(window, |this, window, cx| {
            this.focus.focus(window, cx);
            window.defer(cx, |window, _| window.refresh());
        })
        .detach();

        let store = FileStore::from_env();
        let (config, config_warning) = store.load_config_with_warning();
        let app_state = store.load_state_or_default();
        let is_dark = resolve_is_dark(config.appearance, window.appearance());
        let volume = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .step(5.)
                .default_value(f32::from(config.volume_percent))
        });
        cx.subscribe_in(
            &volume,
            window,
            |this, _, event: &SliderEvent, window, cx| match event {
                SliderEvent::Change(value) => {
                    let volume = slider_percent(value.end());
                    this.config.volume_percent = volume;
                    // Heard while dragging, if the player can do that.
                    this.player.set_volume_percent(volume);
                    cx.notify();
                }
                SliderEvent::Release(value) => {
                    this.settle_focus(window, cx);
                    this.set_volume_percent(slider_percent(value.end()), cx);
                }
            },
        )
        .detach();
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

        // Pick up where the last session left off, without playing.
        let cued = app_state
            .last_station_url
            .as_ref()
            .and_then(|url| {
                app_state
                    .recent_stations
                    .iter()
                    .chain(&library)
                    .chain(&featured)
                    .find(|station| &station.url == url)
            })
            .unwrap_or(&featured[0])
            .clone();

        let rail_scope = if library.len() > 1
            || (!library.is_empty() && !app_state.recent_stations.is_empty())
        {
            RailScope::Saved
        } else {
            RailScope::Picks
        };
        let station_meta: HashMap<String, directory::StationMeta> =
            directory::featured_meta().into_iter().collect();

        let mut desktop = Self {
            player: Player::with_options(cued, config.equalizer_preset, config.volume_percent),
            state: PlaybackState::Stopped,
            #[cfg(target_os = "linux")]
            mpris,
            #[cfg(any(target_os = "macos", windows))]
            media_controls,
            tab: Tab::NowPlaying,
            path,
            library,
            rows: featured.clone(),
            rail_scope,
            rail_rows: Vec::new(),
            rail_input,
            rail_scroll: UniformListScrollHandle::new(),
            rail_list_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            rail_cursor: 0,
            station_meta,
            play_queue: featured.clone(),
            saved_search: None,
            featured,
            scroll: UniformListScrollHandle::new(),
            focus,
            list_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            list_cursor: 0,
            cancel_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            input,
            volume,
            audible_volume: match config.volume_percent {
                0 => QUIET_VOLUME,
                volume => volume,
            },
            sound_change_due: None,
            search: None,
            search_query: None,
            last_failed_query: None,
            search_mirror: 0,
            popular_fetch,
            popular_mirror: 0,
            active_genre: None,
            recent_view: RecentView::Stations,
            settings_view: SettingsView::General,
            selected_license: 0,
            settings_scroll: ScrollHandle::new(),
            license_scroll: ScrollHandle::new(),
            showing_results: false,
            alert: None,
            toast: None,
            last_error: None,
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
            is_dark,
            sleep_timer: SleepTimer::new(),
            sleep_minutes: 0,
            sleep_remaining_secs: None,
            launch_at_login: login_item::is_enabled(),
            player_label: String::new(),
            update_state: UpdateCheckState::Idle,
            install_support: updater::InstallSupport::Unsupported,
            update_fetch: None,
        };
        if let Some(warning) = config_warning {
            tracing::warn!(%warning, "using default settings");
            desktop.set_operation_error(
                "Read Your Settings",
                "ShoutKit is using the default settings. Fix config.json in the data folder \
                 and reopen ShoutKit. If you change a setting first, your file is kept as a \
                 .bak copy.",
                &warning,
            );
        }
        desktop.apply_window_appearance(window);
        desktop.apply_color_appearance(window, cx);
        desktop.refresh_rail_rows(cx);
        desktop.prefetch_visible_favicons();
        // Say what is missing before the first Play, not after it fails.
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async { has_audio_player() })
                .await;
            if !found {
                let _ = this.update(cx, |this, cx| {
                    if this.alert.is_none() {
                        this.alert = Some(DisplayableAlert::MissingAudioBackend { details: None });
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        desktop
    }

    fn set_notice(&mut self, message: impl Into<String>) {
        self.toast = Some(Toast {
            message: message.into(),
            until: Instant::now() + TOAST_TIME,
            removed: None,
        });
    }

    fn poll_toast(&mut self, cx: &mut Context<Self>) {
        if self
            .toast
            .as_ref()
            .is_some_and(|toast| Instant::now() >= toast.until)
        {
            self.toast = None;
            cx.notify();
        }
    }

    /// Give the player keys back after a click. Someone working from the
    /// keyboard keeps their place instead.
    pub(crate) fn settle_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.last_input_was_keyboard() {
            self.focus.focus(window, cx);
        }
    }

    fn set_last_error(&mut self, raw: impl AsRef<str>) {
        self.last_error = Some(sanitize_diagnostic_text(raw.as_ref()));
    }

    fn set_storage_error(&mut self, operation: &str, error: &dyn std::fmt::Display) {
        let details = error.to_string();
        self.set_last_error(format!("{operation}: {details}"));
        self.alert = Some(DisplayableAlert::StorageFailed {
            operation: operation.to_owned(),
            details,
        });
    }

    /// For failures that have nothing to do with ShoutKit's own data.
    fn set_operation_error(
        &mut self,
        operation: &str,
        suggestion: &str,
        error: &dyn std::fmt::Display,
    ) {
        let details = error.to_string();
        self.set_last_error(format!("{operation}: {details}"));
        self.alert = Some(DisplayableAlert::OperationFailed {
            operation: operation.to_owned(),
            suggestion: suggestion.to_owned(),
            details,
        });
    }

    fn save_settings(&mut self) {
        if let Err(error) = self.store.save_config(&self.config) {
            self.set_storage_error("save settings", &error);
        }
    }

    fn shutdown(&mut self) {
        self.search = None;
        self.popular_fetch = None;
        self.update_fetch = None;
        self.artwork_manager.cancel_all();
        #[cfg(any(target_os = "macos", windows))]
        if let Some(controls) = &mut self.media_controls {
            controls.detach();
        }
        let _ = self.player.stop();
    }

    fn clear_recents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_clear_history(
            match self.recent_view {
                RecentView::Stations => HistoryScope::RecentStations,
                RecentView::Tracks => HistoryScope::HeardTracks,
            },
            window,
            cx,
        );
    }

    pub(crate) fn request_clear_history(
        &mut self,
        scope: HistoryScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.alert = Some(DisplayableAlert::ConfirmClearHistory {
            scope,
            recent_count: self.app_state.recent_stations.len(),
            heard_count: self.app_state.heard_tracks.len(),
        });
        if window.last_input_was_keyboard() {
            self.cancel_focus.focus(window, cx);
        }
        cx.notify();
    }

    fn clear_history(&mut self, scope: HistoryScope, cx: &mut Context<Self>) {
        if scope != HistoryScope::HeardTracks {
            self.app_state.recent_stations.clear();
            self.app_state.last_station_url = None;
        }
        if scope != HistoryScope::RecentStations {
            self.app_state.heard_tracks.clear();
        }
        if let Err(error) = self.store.save_state(&self.app_state) {
            self.set_storage_error("clear history", &error);
        } else {
            self.alert = None;
            self.set_notice(match scope {
                HistoryScope::RecentStations => "Removed your recent stations.",
                HistoryScope::HeardTracks => "Removed your heard tracks.",
                HistoryScope::All => "Removed your recent stations and heard tracks.",
            });
        }
        if self.tab == Tab::Recent {
            self.filter(cx);
        }
        self.refresh_rail_rows(cx);
    }

    pub(crate) fn toggle_launch_at_login(&mut self, cx: &mut Context<Self>) {
        let next = !self.launch_at_login;
        match login_item::set_enabled(next) {
            Ok(enabled) => {
                self.launch_at_login = enabled;
            }
            Err(error) => {
                tracing::warn!(%error, "launch-at-login update failed");
                self.launch_at_login = login_item::is_enabled();
                self.set_last_error(format!("Launch on login failed: {error}"));
                if cfg!(target_os = "macos") {
                    self.alert = Some(DisplayableAlert::LoginItemNeedsApproval {
                        details: Some(error.to_string()),
                    });
                } else {
                    self.set_operation_error(
                        "Change Open at Login",
                        "Check your system's startup settings.",
                        &error,
                    );
                }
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
        // Moving between settings tabs leaves the pressed tab on screen; every
        // other way in or out removes whatever had the focus.
        let between_tabs = self.tab == Tab::Settings
            && self.settings_view != SettingsView::Licenses
            && view != SettingsView::Licenses;
        self.set_search_aside(cx);
        if self.tab != Tab::Settings {
            self.clear_transient_alert();
        }
        if view == SettingsView::Diagnostics {
            self.player_label = detect_audio_backends();
        }
        self.tab = Tab::Settings;
        self.settings_view = view;
        self.launch_at_login = login_item::is_enabled();
        self.settings_scroll.scroll_to_item(0);
        if between_tabs {
            self.settle_focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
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
        self.set_notice(format!("Copied the {} license.", license.spdx));
        cx.notify();
    }

    pub(crate) fn handle_alert_action(
        &mut self,
        action: AlertAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            AlertAction::Retry => {
                let retry_kind = self.alert.as_ref().map(|alert| match alert {
                    DisplayableAlert::DirectoryUnavailable { .. } => 1,
                    DisplayableAlert::PlaybackFailed { .. }
                    | DisplayableAlert::BrokenAudioBackend { .. }
                    | DisplayableAlert::NoSoundDevice
                    | DisplayableAlert::MissingAudioBackend { .. } => 2,
                    _ => 0,
                });
                match retry_kind {
                    Some(1) => self.retry_failed_search(cx),
                    Some(2) => self.set_playing(true, cx),
                    _ => {
                        self.alert = None;
                        cx.notify();
                    }
                }
            }
            AlertAction::CopyDetails => {
                if let Some(details) = self
                    .alert
                    .as_ref()
                    .and_then(DisplayableAlert::copyable_details)
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(details));
                    self.set_notice("Copied the error details.");
                    cx.notify();
                }
            }
            AlertAction::CopyInstallCommand => {
                if let Some(command) = audio_backend_install_command() {
                    cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()));
                    self.set_notice(format!("Copied “{command}”."));
                    cx.notify();
                }
            }
            AlertAction::OpenPlayerDownload => cx.open_url(PLAYER_DOWNLOAD_URL),
            AlertAction::OpenLoginItemsSettings => {
                #[cfg(target_os = "macos")]
                cx.open_url(login_item::LOGIN_ITEMS_SETTINGS_URL);
                #[cfg(not(target_os = "macos"))]
                {
                    self.set_notice("Open your system startup settings to allow ShoutKit.");
                    cx.notify();
                }
            }
            AlertAction::RevealDataFolder => self.reveal_data_folder(cx),
            AlertAction::ExportDiagnostics => self.export_diagnostics_dialog(window, cx),
            AlertAction::ConfirmClearHistory => {
                if let Some(DisplayableAlert::ConfirmClearHistory { scope, .. }) = self.alert {
                    self.clear_history(scope, cx);
                }
            }
            AlertAction::Dismiss => {
                self.alert = None;
                cx.notify();
            }
        }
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
        self.set_notice(format!("Copied “{label}”."));
        cx.notify();
    }

    fn prefetch_visible_favicons(&mut self) {
        if let Some(favicon) = self.player.current.favicon.clone() {
            self.artwork_manager.request_station_favicon(&favicon);
        }
        for station in self.rail_rows.iter().take(14) {
            if let Some(favicon) = &station.favicon {
                self.artwork_manager.request_station_favicon(favicon);
            }
        }
        for station in self.rows.iter().take(14) {
            if let Some(favicon) = &station.favicon {
                self.artwork_manager.request_station_favicon(favicon);
            }
        }
    }

    pub(crate) fn switch(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if tab == Tab::Settings {
            self.open_settings(SettingsView::General, window, cx);
            return;
        }
        self.settle_focus(window, cx);
        if tab == self.tab {
            return;
        }
        self.set_search_aside(cx);
        self.tab = tab;
        self.clear_transient_alert();
        if tab == Tab::NowPlaying {
            cx.notify();
            return;
        }
        if tab == Tab::Recent
            && !self.app_state.heard_tracks.is_empty()
            && self.app_state.recent_stations.is_empty()
        {
            self.recent_view = RecentView::Tracks;
        }
        let saved = (tab == Tab::Discover)
            .then(|| self.saved_search.take())
            .flatten();
        let text = saved.as_ref().map_or("", |s| s.text.as_str()).to_owned();
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.set_placeholder(tab.search_hint(), window, cx);
        });
        let Some(saved) = saved else {
            self.filter(cx);
            return;
        };
        self.active_genre = saved.genre;
        self.showing_results = true;
        self.rows = saved.rows;
        self.list_cursor = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        if let Some(query) = saved.unfinished {
            self.start_directory_query(&query, 0, cx);
        }
        cx.notify();
    }

    pub(crate) fn set_rail_scope(&mut self, scope: RailScope, cx: &mut Context<Self>) {
        if self.rail_scope == scope {
            return;
        }
        self.rail_scope = scope;
        self.rail_cursor = 0;
        self.rail_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.refresh_rail_rows(cx);
    }

    pub(crate) fn refresh_rail_rows(&mut self, cx: &mut Context<Self>) {
        let query = self.rail_input.read(cx).value().trim().to_lowercase();
        let source = match self.rail_scope {
            RailScope::Saved => &self.library,
            RailScope::Recent => &self.app_state.recent_stations,
            RailScope::Picks => &self.featured,
        };
        self.rail_rows = source
            .iter()
            .filter(|s| {
                query.is_empty()
                    || s.name.to_lowercase().contains(&query)
                    || s.genre.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();
        self.rail_cursor = self.rail_cursor.min(self.rail_rows.len().saturating_sub(1));
        self.prefetch_visible_favicons();
        cx.notify();
    }

    fn submit_rail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.rail_rows.is_empty() {
            self.activate_rail_row(0, cx);
            self.focus.focus(window, cx);
        }
    }

    pub(crate) fn activate_rail_row(&mut self, index: usize, cx: &mut Context<Self>) {
        self.rail_cursor = index;
        let Some(station) = self.rail_rows.get(index).cloned() else {
            return;
        };
        if self.player.active() && station.url == self.player.current.url {
            if self.tab == Tab::Settings {
                self.tab = Tab::NowPlaying;
                cx.notify();
            } else {
                self.set_playing(false, cx);
            }
        } else {
            self.play_queue.clone_from(&self.rail_rows);
            self.play_station(&station, cx);
        }
    }

    fn move_rail_cursor(&mut self, to: usize, cx: &mut Context<Self>) {
        self.rail_cursor = to.min(self.rail_rows.len().saturating_sub(1));
        self.rail_scroll
            .scroll_to_item(self.rail_cursor, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub(crate) fn copy_current_track(&mut self, cx: &mut Context<Self>) {
        let Some(track) = &self.now_playing else {
            return;
        };
        let Some(title) = &track.title else {
            return;
        };
        let label = match &track.artist {
            Some(artist) => format!("{artist} - {title}"),
            None => title.clone(),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(label.clone()));
        self.set_notice(format!("Copied “{label}”."));
        cx.notify();
    }

    pub(crate) fn cycle_appearance_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.config.appearance {
            AppearanceMode::System => AppearanceMode::Light,
            AppearanceMode::Light => AppearanceMode::Dark,
            AppearanceMode::Dark => AppearanceMode::System,
        };
        self.set_appearance_mode(next, window, cx);
        self.set_notice(format!("Theme: {}", next.label()));
        cx.notify();
    }

    fn clear_transient_alert(&mut self) {
        if matches!(
            self.alert,
            Some(
                DisplayableAlert::DirectoryUnavailable { .. }
                    | DisplayableAlert::ConfirmClearHistory { .. }
            )
        ) {
            self.alert = None;
        }
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        // Cancel the old request before updating the rows for the new filter.
        self.search = None;
        self.search_query = None;
        self.last_failed_query = None;
        self.active_genre = None;
        self.showing_results = false;
        self.clear_transient_alert();
        self.rows = self.matching_rows(cx);
        self.list_cursor = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.prefetch_visible_favicons();
        cx.notify();
    }

    fn matching_rows(&self, cx: &Context<Self>) -> Vec<Station> {
        let text = self.input.read(cx).value().trim().to_lowercase();
        let source = match self.tab {
            Tab::Discover => &self.featured,
            Tab::Recent => &self.app_state.recent_stations,
            Tab::Library => &self.library,
            Tab::NowPlaying | Tab::Settings => return self.rows.clone(),
        };
        source
            .iter()
            .filter(|s| {
                s.name.to_lowercase().contains(&text) || s.genre.to_lowercase().contains(&text)
            })
            .cloned()
            .collect()
    }

    fn set_recent_view(&mut self, view: RecentView, cx: &mut Context<Self>) {
        if self.recent_view == view {
            return;
        }
        self.recent_view = view;
        self.list_cursor = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn showing_tracks(&self) -> bool {
        self.tab == Tab::Recent && self.recent_view == RecentView::Tracks
    }

    fn list_len(&self) -> usize {
        if self.showing_tracks() {
            self.app_state.heard_tracks.len()
        } else {
            self.rows.len()
        }
    }

    fn move_list_cursor(&mut self, to: usize, cx: &mut Context<Self>) {
        self.list_cursor = to.min(self.list_len().saturating_sub(1));
        self.scroll
            .scroll_to_item(self.list_cursor, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// What clicking the row does: copy a track, or play or stop a station.
    fn activate_row(&mut self, index: usize, cx: &mut Context<Self>) {
        self.list_cursor = index;
        if self.showing_tracks() {
            self.copy_heard_track(index, cx);
        } else if self
            .rows
            .get(index)
            .is_some_and(|s| self.player.active() && s.url == self.player.current.url)
        {
            self.set_playing(false, cx);
        } else {
            self.tune(index, cx);
        }
    }
}

#[allow(
    dead_code,
    reason = "the native-desktop-smoke harness supplies its own entry point"
)]
/// Put panics in the log file too. An app opened from a launcher has no
/// terminal to print them to.
fn log_panics() {
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        tracing::error!(%panic, "ShoutKit crashed");
        print(panic);
    }));
}

fn main() -> Result<()> {
    init_tracing(false);
    log_panics();
    let path = JsonStationRepository::default_path()?;
    let (library, problem) = open_library(&path);
    run(
        path,
        library,
        directory::featured()?,
        move |desktop, _, cx| {
            if let Some(error) = problem {
                desktop.update(cx, |desktop, cx| {
                    desktop.set_operation_error(
                        "Open Your Library",
                        "Your stations file is still in the data folder. The details say \
                         where, and what was wrong with it.",
                        &error,
                    );
                    cx.notify();
                });
            }
        },
    );
    Ok(())
}
