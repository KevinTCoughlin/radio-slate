#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod artwork;
mod directory;
mod http;
mod login_item;
#[cfg(any(target_os = "macos", windows))]
mod media_controls;
mod player;
pub(crate) mod settings;
pub(crate) mod updater;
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
    WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, prelude::*,
    px, size,
};
use gpui_component::{
    Root, Theme, ThemeMode,
    input::{InputEvent, InputState},
    slider::{SliderEvent, SliderState},
};
#[cfg(target_os = "linux")]
use radio_slate::infrastructure::{MprisCommand, MprisHandle, spawn_mpris_service};
#[cfg(unix)]
use radio_slate::ui::quit_signals::{QuitSignals, exit_status};
use radio_slate::{
    application::{
        AlertAction, DisplayableAlert, HistoryScope, PLAYER_DOWNLOAD_URL,
        audio_backend_install_command, classify_playback_error,
    },
    config::{AppConfig, AppState, AppearanceMode, FileStore, PopularCache},
    core::{
        metadata::AudioTrackInfo,
        playback::{EqualizerPreset, SleepTimer},
    },
    domain::{PlaybackState, Station, StationRepository},
    infrastructure::{
        DiagnosticsContext, HttpAudioPlayer, JsonStationRepository, RELEASES_API_URL,
        UpdateCheckState, build_diagnostics_report, detect_audio_backends, evaluate_releases_json,
        has_audio_player,
        import_export::{export_to_json, export_to_m3u, export_to_path, import_from_path},
        init_tracing, log_file_path, reveal_in_file_manager, sanitize_diagnostic_text,
    },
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

#[derive(Clone)]
struct AppLaunchContext {
    path: PathBuf,
    library: Vec<Station>,
    featured: Vec<Station>,
}

impl Global for AppLaunchContext {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Discover,
    Recent,
    Library,
    Settings,
}

impl Tab {
    fn search_hint(self) -> &'static str {
        match self {
            Self::Discover | Self::Settings => "Search stations",
            Self::Recent => "Filter recent stations",
            Self::Library => "Filter your library",
        }
    }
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

fn station_count(count: usize) -> String {
    format!("{count} station{}", if count == 1 { "" } else { "s" })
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

fn is_dark_appearance(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

fn theme_mode(is_dark: bool) -> ThemeMode {
    if is_dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    }
}

/// Switch the component theme, with the search field's outline and focus ring
/// dark or light enough to find.
fn apply_theme(is_dark: bool, window: Option<&mut Window>, cx: &mut App) {
    Theme::change(theme_mode(is_dark), window, cx);
    let palette = view::Palette::for_appearance(is_dark, false);
    Theme::update(cx, |theme| {
        theme.ring = palette.accent.into();
        if !is_dark {
            theme.input = gpui::rgb(0x007d_8f9b).into();
        }
    });
}

fn resolve_is_dark(mode: AppearanceMode, window_appearance: WindowAppearance) -> bool {
    match mode {
        AppearanceMode::System => is_dark_appearance(window_appearance),
        AppearanceMode::Light => false,
        AppearanceMode::Dark => true,
    }
}

fn window_appearance_override(mode: AppearanceMode) -> Option<WindowAppearance> {
    match mode {
        AppearanceMode::System => None,
        AppearanceMode::Light => Some(WindowAppearance::Light),
        AppearanceMode::Dark => Some(WindowAppearance::Dark),
    }
}

/// How long a passing notice stays up.
const TOAST_TIME: Duration = Duration::from_secs(4);
/// Long enough to press Undo.
const UNDO_TIME: Duration = Duration::from_secs(8);
/// How long the player gets to take a sound change while it plays. If it does
/// not, the stream restarts, once for a whole burst of changes.
const SOUND_SETTLE_TIME: Duration = Duration::from_millis(400);

/// Where Unmute goes when the last volume is not known: nobody likes a shock.
const QUIET_VOLUME: u8 = 30;

/// A passing notice drawn over the page, so it never moves what is under it.
struct Toast {
    message: String,
    until: Instant,
    /// A library entry just removed and where it was, to put back on Undo.
    removed: Option<(usize, Station)>,
}

/// A Discover search set aside while another tab is showing.
struct SavedSearch {
    text: String,
    genre: Option<&'static str>,
    rows: Vec<Station>,
    /// Still loading, or failed, so ask again on return.
    unfinished: Option<SearchQuery>,
}

enum DirectorySearch {
    Reading(directory::Search),
    Parsing { _task: Task<()> },
}

enum UpdateFetch {
    Reading(http::BoundedFetch),
    Parsing { _task: Task<()> },
    Installing { _task: Task<()> },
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
                            this.record_playback_error(&error.to_string());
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

        let mut desktop = Self {
            player: Player::with_options(cued, config.equalizer_preset, config.volume_percent),
            state: PlaybackState::Stopped,
            #[cfg(target_os = "linux")]
            mpris,
            #[cfg(any(target_os = "macos", windows))]
            media_controls,
            tab: Tab::Discover,
            path,
            library,
            rows: featured.clone(),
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

    fn undo_removal(&mut self, cx: &mut Context<Self>) {
        if let Some((index, station)) = self.toast.take().and_then(|toast| toast.removed) {
            match restore_to_library(&self.path, index, station) {
                Ok(library) => self.set_library(library, cx),
                Err(error) => self.set_storage_error("update library", &error),
            }
        }
        cx.notify();
    }

    fn set_library(&mut self, library: Vec<Station>, cx: &mut Context<Self>) {
        self.library = library;
        if self.tab == Tab::Library {
            self.rows = self.matching_rows(cx);
            self.list_cursor = self.list_cursor.min(self.rows.len().saturating_sub(1));
        }
        self.clear_transient_alert();
    }

    fn toggle_mute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let volume = if self.config.volume_percent == 0 {
            self.audible_volume
        } else {
            0
        };
        self.volume.update(cx, |slider, cx| {
            slider.set_value(f32::from(volume), window, cx);
        });
        self.set_volume_percent(volume, cx);
    }

    fn record_playback_error(&mut self, details: &str) {
        self.set_last_error(details);
        self.alert = Some(classify_playback_error(&self.player.current.name, details));
    }

    pub(crate) fn playback_state_label(&self) -> &'static str {
        match self.state {
            PlaybackState::Stopped => "Stopped",
            PlaybackState::Buffering(_) => "Connecting",
            PlaybackState::Playing(_) => "Playing",
        }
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

    fn apply_color_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.set_window_appearance(window_appearance_override(self.config.appearance));
        self.is_dark = resolve_is_dark(self.config.appearance, window.appearance());
        apply_theme(self.is_dark, Some(window), cx);
    }

    pub(crate) fn set_appearance_mode(
        &mut self,
        mode: AppearanceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config.appearance = mode;
        if let Err(error) = self.store.save_config(&self.config) {
            self.set_storage_error("save settings", &error);
        }
        self.apply_color_appearance(window, cx);
        cx.notify();
    }

    pub(crate) fn toggle_window_glass(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.config.window_glass = !self.config.window_glass;
        if let Err(error) = self.store.save_config(&self.config) {
            self.set_storage_error("save settings", &error);
        }
        self.apply_window_appearance(window);
        cx.notify();
    }

    pub(crate) fn toggle_hide_titlebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.config.hide_titlebar = !self.config.hide_titlebar;
        if let Err(error) = self.store.save_config(&self.config) {
            self.set_storage_error("save settings", &error);
        }
        self.apply_window_appearance(window);
        cx.notify();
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
        if let Some(track) = self.now_playing.clone() {
            if self
                .app_state
                .record_heard_track(&track, &self.player.current.name)
                && let Err(error) = self.store.save_state(&self.app_state)
            {
                self.set_storage_error("save listening history", &error);
            }
            if self.config.fetch_album_artwork {
                self.artwork_manager.request_album_art(&track);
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
            if self.player.active() {
                self.set_notice("The sleep timer stopped playback.");
                self.set_playing(false, cx);
            }
            cx.notify();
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
            if let Err(error) = self.player.play(station) {
                self.record_playback_error(&error.to_string());
            } else {
                self.alert = None;
            }
        }
    }

    fn cycle_equalizer(&mut self, cx: &mut Context<Self>) {
        let next = self.config.equalizer_preset.next();
        self.set_equalizer_preset(next, cx);
    }

    /// Once a burst of volume or equalizer changes is over, restart if the
    /// player did not take them.
    fn restart_when_settled(&mut self) {
        self.sound_change_due = self
            .player
            .active()
            .then(|| Instant::now() + SOUND_SETTLE_TIME);
    }

    fn poll_sound_change(&mut self, cx: &mut Context<Self>) {
        if self
            .sound_change_due
            .is_some_and(|due| Instant::now() >= due)
        {
            self.sound_change_due = None;
            if self.player.needs_restart_for_sound() {
                self.restart_active_playback();
                self.sync(cx);
            }
        }
    }

    pub(crate) fn set_equalizer_preset(&mut self, preset: EqualizerPreset, cx: &mut Context<Self>) {
        if self.config.equalizer_preset == preset {
            return;
        }
        self.config.equalizer_preset = preset;
        if let Err(error) = self.store.save_config(&self.config) {
            self.set_storage_error("save settings", &error);
        }
        self.player.set_equalizer(preset);
        self.restart_when_settled();
        cx.notify();
    }

    pub(crate) fn set_volume_percent(&mut self, volume: u8, cx: &mut Context<Self>) {
        let clamped = volume.min(100);
        self.config.volume_percent = clamped;
        if clamped > 0 {
            self.audible_volume = clamped;
        }
        if let Err(error) = self.store.save_config(&self.config) {
            self.set_storage_error("save settings", &error);
        }
        self.player.set_volume_percent(clamped);
        self.restart_when_settled();
        cx.notify();
    }

    fn toggle_album_artwork(&mut self, cx: &mut Context<Self>) {
        self.config.fetch_album_artwork = !self.config.fetch_album_artwork;
        if let Err(error) = self.store.save_config(&self.config) {
            self.set_storage_error("save settings", &error);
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

    pub(crate) fn toggle_include_prereleases(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update_fetch, Some(UpdateFetch::Installing { .. })) {
            return;
        }
        self.config.include_prereleases = !self.config.include_prereleases;
        if let Err(error) = self.store.save_config(&self.config) {
            self.set_storage_error("save settings", &error);
        }
        // Cancel any in-flight check so a response from the previous channel
        // cannot overwrite the new setting's state.
        self.update_fetch = None;
        self.update_state = UpdateCheckState::Idle;
        cx.notify();
    }

    #[allow(dead_code, reason = "inspected by native desktop smoke tests")]
    pub(crate) fn include_prereleases(&self) -> bool {
        self.config.include_prereleases
    }

    #[allow(dead_code, reason = "inspected by native desktop smoke tests")]
    pub(crate) fn update_state(&self) -> &UpdateCheckState {
        &self.update_state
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
        } else {
            cx.notify();
        }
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

    pub(crate) fn copy_library_m3u(&mut self, cx: &mut Context<Self>) {
        let playlist = export_to_m3u(&self.library);
        cx.write_to_clipboard(ClipboardItem::new_string(playlist));
        self.set_notice(format!(
            "Copied {} as an M3U playlist.",
            station_count(self.library.len())
        ));
        cx.notify();
    }

    pub(crate) fn copy_library_json(&mut self, cx: &mut Context<Self>) {
        match export_to_json(&self.library) {
            Ok(json) => {
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                self.set_notice(format!(
                    "Copied {} as JSON.",
                    station_count(self.library.len())
                ));
            }
            Err(error) => {
                self.set_operation_error(
                    "Copy the Library",
                    "Try saving a backup instead.",
                    &error,
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn copy_data_folder(&mut self, cx: &mut Context<Self>) {
        let target = self
            .store
            .config_dir()
            .map_or_else(|| self.path.clone(), PathBuf::from);
        cx.write_to_clipboard(ClipboardItem::new_string(target.display().to_string()));
        self.set_notice("Copied the data folder path.");
        cx.notify();
    }

    pub(crate) fn reveal_data_folder(&mut self, cx: &mut Context<Self>) {
        let target = self
            .store
            .config_dir()
            .map_or_else(|| self.path.clone(), PathBuf::from);
        if let Err(error) = reveal_in_file_manager(&target) {
            tracing::warn!(%error, path = %target.display(), "failed to reveal data folder");
            self.set_operation_error(
                "Open the Data Folder",
                "Copy its path and open it yourself.",
                &error,
            );
            cx.notify();
        }
    }

    pub(crate) fn reveal_log_file(&mut self, cx: &mut Context<Self>) {
        let Some(log_path) = log_file_path() else {
            self.set_notice("There is no log file yet.");
            cx.notify();
            return;
        };
        let target = if log_path.exists() {
            log_path
        } else if let Some(parent) = log_path.parent() {
            parent.to_path_buf()
        } else {
            log_path
        };
        if let Err(error) = reveal_in_file_manager(&target) {
            tracing::warn!(%error, path = %target.display(), "failed to reveal log file");
            self.set_operation_error(
                "Open the Log File",
                "Its location is in Settings, under Diagnostics.",
                &error,
            );
            cx.notify();
        }
    }

    fn diagnostics_context(&self) -> DiagnosticsContext {
        let config_path = self.store.config_dir().map(|d| d.join("config.json"));
        DiagnosticsContext {
            config_path,
            log_path: log_file_path(),
            config: self.config.clone(),
            library_count: self.library.len(),
            recent_count: self.app_state.recent_stations.len(),
            heard_count: self.app_state.heard_tracks.len(),
            playback_state: self.playback_state_label().to_owned(),
            current_station_name: Some(self.player.current.name.clone()),
            current_station_url: Some(self.player.current.url.clone()),
            last_error: self.last_error.clone(),
            ..DiagnosticsContext::default()
        }
    }

    pub(crate) fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let ctx = self.diagnostics_context();
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move { build_diagnostics_report(&ctx) })
                .await;
            let _ = this.update(cx, |this, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(report));
                this.set_notice("Copied the diagnostics report.");
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn export_diagnostics_dialog(&mut self, window: &Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Export Diagnostics")
            .set_file_name("shoutkit-diagnostics.txt")
            .add_filter("Diagnostics Report", &["txt", "log"])
            .set_parent(window)
            .save_file();
        let ctx = self.diagnostics_context();
        cx.spawn(async move |this, cx| {
            let Some(handle) = dialog.await else {
                return;
            };
            let export_path = handle.path().to_path_buf();
            let display_name = handle.file_name();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let report = build_diagnostics_report(&ctx);
                    std::fs::write(&export_path, report)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        tracing::info!(file = %display_name, "exported diagnostics report");
                        this.set_notice(format!("Saved the diagnostics report to {display_name}."));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "diagnostics export failed");
                        this.set_operation_error(
                            "Export Diagnostics",
                            "Choose another folder and try again.",
                            &error,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_fetch.is_some() {
            return;
        }
        self.update_state = UpdateCheckState::Checking;
        match http::BoundedFetch::start(RELEASES_API_URL, http::FetchPolicy::GITHUB_RELEASES_API) {
            Ok(fetch) => {
                self.update_fetch = Some(UpdateFetch::Reading(fetch));
            }
            Err(error) => {
                tracing::warn!(%error, "failed to start update check");
                self.update_state = UpdateCheckState::Failed {
                    message: error.to_string(),
                };
            }
        }
        cx.notify();
    }

    pub(crate) fn install_available_update(&mut self, cx: &mut Context<Self>) {
        if self.update_fetch.is_some() {
            return;
        }
        let UpdateCheckState::UpdateAvailable { latest, .. } = self.update_state.clone() else {
            return;
        };
        let Some(asset) = latest.asset.clone() else {
            self.update_state = UpdateCheckState::Failed {
                message: "No downloadable release asset matched this platform.".to_owned(),
            };
            cx.notify();
            return;
        };
        let Some(target) = updater::detect_install_target() else {
            self.update_state = UpdateCheckState::Failed {
                message: "In-app install requires running from an installed ShoutKit app bundle."
                    .to_owned(),
            };
            cx.notify();
            return;
        };

        self.update_state = UpdateCheckState::Downloading {
            latest: latest.clone(),
        };
        let task = cx.spawn(async move |this, cx| {
            let downloaded = cx
                .background_executor()
                .spawn(async move { updater::download_release_archive(&asset) })
                .await;
            let staged = match downloaded {
                Ok(staged) => staged,
                Err(error) => {
                    let message = format!("{error:#}");
                    let _ = this.update(cx, |this, cx| {
                        tracing::warn!(%message, "update download failed");
                        this.update_fetch = None;
                        this.update_state = UpdateCheckState::Failed { message };
                        cx.notify();
                    });
                    return;
                }
            };

            let _ = this.update(cx, |this, cx| {
                this.update_state = UpdateCheckState::Installing {
                    latest: latest.clone(),
                };
                cx.notify();
            });

            let installed = cx
                .background_executor()
                .spawn(async move { updater::verify_and_install_staged(&staged, &target) })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.update_fetch = None;
                this.update_state = match installed {
                    Ok(relaunch_target) => UpdateCheckState::ReadyToRelaunch {
                        latest,
                        relaunch_target,
                    },
                    Err(error) => {
                        let message = format!("{error:#}");
                        tracing::warn!(%message, "update installation failed");
                        UpdateCheckState::Failed { message }
                    }
                };
                cx.notify();
            });
        });
        self.update_fetch = Some(UpdateFetch::Installing { _task: task });
        cx.notify();
    }

    pub(crate) fn relaunch_after_update(&mut self, cx: &mut Context<Self>) {
        let UpdateCheckState::ReadyToRelaunch {
            relaunch_target, ..
        } = self.update_state.clone()
        else {
            return;
        };
        let _ = self.player.stop();
        if let Err(error) = updater::relaunch(&relaunch_target) {
            let message = format!("{error:#}");
            tracing::warn!(%message, "relaunch after update failed");
            self.update_state = UpdateCheckState::Failed { message };
            cx.notify();
            return;
        }
        cx.quit();
    }

    pub(crate) fn evaluate_update_payload(&mut self, raw_json: String, cx: &mut Context<Self>) {
        self.update_state = UpdateCheckState::Checking;
        let include_prereleases = self.config.include_prereleases;
        let current_version = settings::current_app_version();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    evaluate_releases_json(&raw_json, current_version, include_prereleases)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.update_fetch = None;
                this.update_state = match result {
                    Ok(state) => state,
                    Err(message) => {
                        tracing::warn!(%message, "update check parse failed");
                        UpdateCheckState::Failed { message }
                    }
                };
                cx.notify();
            });
        });
        self.update_fetch = Some(UpdateFetch::Parsing { _task: task });
        cx.notify();
    }

    fn poll_updates(&mut self, cx: &mut Context<Self>) {
        let Some(UpdateFetch::Reading(fetch)) = &mut self.update_fetch else {
            return;
        };
        match fetch.poll() {
            Ok(None) => {}
            Ok(Some(bytes)) => match String::from_utf8(bytes) {
                Ok(raw) => self.evaluate_update_payload(raw, cx),
                Err(_) => {
                    self.update_fetch = None;
                    self.update_state = UpdateCheckState::Failed {
                        message: "Response was not valid UTF-8.".to_owned(),
                    };
                    cx.notify();
                }
            },
            Err(error) => {
                tracing::warn!(%error, "update check request failed");
                self.update_fetch = None;
                self.update_state = UpdateCheckState::Failed {
                    message: error.to_string(),
                };
                cx.notify();
            }
        }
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
                        this.set_notice(status);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "library import failed");
                        this.set_operation_error(
                            "Import Stations",
                            "Choose a PLS, M3U or JSON file with radio stations in it.",
                            &error,
                        );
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
                        this.set_notice(format!(
                            "Saved {} to {display_name}.",
                            station_count(count)
                        ));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "library backup failed");
                        this.set_operation_error(
                            "Save the Backup",
                            "Choose another folder and try again.",
                            &error,
                        );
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
        self.set_notice(format!("Copied “{label}”."));
        cx.notify();
    }

    fn record_recent(&mut self, station: &Station, cx: &mut Context<Self>) {
        self.app_state.record_recent_station(station.clone());
        if let Err(error) = self.store.save_state(&self.app_state) {
            self.set_storage_error("save recent stations", &error);
        }
        // Leave the visible order alone: moving the station to the top here
        // would make Next bounce between the two newest stations.
        if self.tab == Tab::Recent && !self.rows.iter().any(|s| s.url == station.url) {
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
        self.sound_change_due = None;
        let result = if playing {
            let station = self.player.current.clone();
            let res = self.player.play(station.clone());
            if res.is_ok() {
                self.record_recent(&station, cx);
            }
            res
        } else {
            // A timer left running would cut off whatever plays next.
            self.set_sleep_timer_minutes(0, cx);
            self.last_raw_track = None;
            self.now_playing = None;
            self.artwork_manager.clear_album_art();
            self.player.stop()
        };
        if let Err(error) = result {
            self.record_playback_error(&error.to_string());
        } else {
            self.alert = None;
        }
        self.sync(cx);
    }

    /// Play a row of the list on screen, which Previous and Next then follow.
    pub(crate) fn tune(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(station) = self.rows.get(index).cloned() else {
            return;
        };
        self.play_queue.clone_from(&self.rows);
        self.play_station(&station, cx);
    }

    fn play_station(&mut self, station: &Station, cx: &mut Context<Self>) {
        self.sound_change_due = None;
        self.last_raw_track = None;
        self.now_playing = None;
        self.artwork_manager.clear_album_art();
        if let Some(favicon) = &station.favicon {
            self.artwork_manager.request_station_favicon(favicon);
        }
        let result = self.player.play(station.clone());
        if result.is_ok() {
            self.record_recent(station, cx);
            self.alert = None;
        } else if let Err(error) = result {
            self.record_playback_error(&error.to_string());
        }
        if !self.showing_tracks()
            && let Some(row) = self.rows.iter().position(|s| s.url == station.url)
        {
            self.list_cursor = row;
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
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
        if let Some(i) = self.player.adjacent(&self.play_queue, forward) {
            let station = self.play_queue[i].clone();
            self.play_station(&station, cx);
        }
    }

    fn switch(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Keep Discover's results for the way back, and stop loading into a list
    /// that is no longer on screen.
    fn set_search_aside(&mut self, cx: &Context<Self>) {
        if self.tab != Tab::Discover || !self.showing_results {
            return;
        }
        self.search = None;
        let unfinished = self.search_query.take().or(self.last_failed_query.take());
        self.saved_search = Some(SavedSearch {
            text: self.input.read(cx).value().to_string(),
            genre: self.active_genre,
            rows: self.rows.clone(),
            unfinished,
        });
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
            Tab::Settings => return self.rows.clone(),
        };
        source
            .iter()
            .filter(|s| {
                s.name.to_lowercase().contains(&text) || s.genre.to_lowercase().contains(&text)
            })
            .cloned()
            .collect()
    }

    fn select_genre(
        &mut self,
        genre: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settle_focus(window, cx);
        let unchanged = match genre {
            Some(_) => self.active_genre == genre && self.showing_results,
            None => !self.showing_results && self.input.read(cx).value().is_empty(),
        };
        if unchanged && self.last_failed_query.is_none() {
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
        self.list_cursor = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        if self.tab != Tab::Discover || self.search.is_some() {
            return;
        }
        self.active_genre = None;
        self.start_directory_query(&SearchQuery::Name(query), 0, cx);
    }

    pub(crate) fn retry_failed_search(&mut self, cx: &mut Context<Self>) {
        if self.search.is_some() {
            return;
        }
        let Some(query) = self.last_failed_query.clone() else {
            return;
        };
        self.start_directory_query(&query, 0, cx);
    }

    fn start_directory_query(
        &mut self,
        query: &SearchQuery,
        mirror_index: usize,
        cx: &mut Context<Self>,
    ) {
        self.showing_results = true;
        self.rows.clear();
        self.list_cursor = 0;
        self.clear_transient_alert();
        self.search_query = Some(query.clone());
        self.last_failed_query = None;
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
                self.last_failed_query = None;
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
                self.last_failed_query = self.search_query.take();
                let details = error.to_string();
                self.set_last_error(format!("Radio Browser unavailable: {details}"));
                self.alert = Some(DisplayableAlert::DirectoryUnavailable { details });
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
        let queue_is_featured = self.play_queue == self.featured;
        merge_stations(&mut self.featured, popular);
        if queue_is_featured {
            self.play_queue.clone_from(&self.featured);
        }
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

    fn is_saved(&self, station: &Station) -> bool {
        self.library.iter().any(|s| s.url == station.url)
    }

    fn save(&mut self, station: Station, cx: &mut Context<Self>) {
        let saved = self.is_saved(&station);
        match change_library(&self.path, station, !saved) {
            Ok((library, removed)) => {
                self.set_library(library, cx);
                self.toast = removed.map(|removed| Toast {
                    message: format!("Removed {} from your library.", removed.1.name),
                    until: Instant::now() + UNDO_TIME,
                    removed: Some(removed),
                });
            }
            Err(error) => self.set_storage_error("update library", &error),
        }
        cx.notify();
    }

    /// The row under the list cursor while the list has the focus, else the
    /// station on the deck.
    fn toggle_saved(&mut self, window: &Window, cx: &mut Context<Self>) {
        let in_list = self.list_focus.is_focused(window) && !self.showing_tracks();
        let station = in_list
            .then(|| self.rows.get(self.list_cursor).cloned())
            .flatten()
            .unwrap_or_else(|| self.player.current.clone());
        self.save(station, cx);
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

fn slider_percent(value: f32) -> u8 {
    // In range and rounded, so the cast cannot truncate.
    value.round().clamp(0., 100.) as u8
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
            let added = station_count(self.added);
            if self.skipped > 0 {
                format!(
                    "Added {added}. Skipped {} that could not be read.",
                    self.skipped
                )
            } else {
                format!("Added {added} to your library.")
            }
        } else if self.parsed > 0 {
            "Every station in that file is already in your library.".to_owned()
        } else {
            "That file has no stations ShoutKit can play.".to_owned()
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
/// The library afterwards, and the entry a removal took out of it with its
/// place. That entry can differ from `station`, which only shares its stream.
type LibraryChange = (Vec<Station>, Option<(usize, Station)>);

fn change_library(path: &std::path::Path, station: Station, save: bool) -> Result<LibraryChange> {
    let mut repo = JsonStationRepository::open(path)?;
    let existing = repo
        .list()
        .into_iter()
        .enumerate()
        .find(|(_, s)| s.url == station.url);
    let mut removed = None;
    match (save, existing) {
        (true, None) => {
            repo.add(station)?;
        }
        (false, Some(entry)) => {
            repo.remove(&entry.1.id)?;
            removed = Some(entry);
        }
        _ => {}
    }
    Ok((repo.list(), removed))
}

fn restore_to_library(
    path: &std::path::Path,
    index: usize,
    station: Station,
) -> Result<Vec<Station>> {
    let mut repo = JsonStationRepository::open(path)?;
    if !repo.list().iter().any(|s| s.url == station.url) {
        repo.insert(index, station)?;
    }
    Ok(repo.list())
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

/// The saved stations, and why they could not be read, if so. ShoutKit opens
/// either way: exiting would look like nothing happened. The file is safe, as
/// a damaged one was moved aside, and saving over a newer one fails.
fn open_library(path: &std::path::Path) -> (Vec<Station>, Option<anyhow::Error>) {
    match JsonStationRepository::open(path) {
        Ok(repo) => {
            if let Some(warning) = repo.skipped_warning() {
                tracing::warn!("{warning}");
            }
            (repo.list(), None)
        }
        Err(error) => {
            tracing::error!(%error, "could not open the station library");
            let library = JsonStationRepository::open(path).map_or_default(|repo| repo.list());
            (library, Some(error))
        }
    }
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

fn open_main_window(
    cx: &mut App,
    path: PathBuf,
    library: Vec<Station>,
    featured: Vec<Station>,
    on_open: impl FnOnce(Entity<Desktop>, &mut Window, &mut App) + 'static,
) -> Task<Result<gpui::WindowHandle<Root>>> {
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
    cx.open_window(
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
                if hide_instead_of_close(&closing, cx) {
                    return false;
                }
                let _ = closing.update(cx, |this, _| this.shutdown());
                true
            });
            on_open(desktop.clone(), window, cx);
            // Root would paint its own solid page under the glass. Desktop always
            // draws a backdrop, so nothing else is needed.
            cx.new(|cx| Root::new(desktop, window, cx).bg(gpui::transparent_black()))
        },
    )
}

/// A Mac app keeps playing when its window closes, and the Dock icon brings
/// the window back. Elsewhere closing the window quits.
fn hide_instead_of_close(desktop: &WeakEntity<Desktop>, cx: &mut App) -> bool {
    let playing = cfg!(target_os = "macos")
        && desktop
            .read_with(cx, |this, _| this.player.active())
            .unwrap_or(false);
    if playing {
        cx.hide();
    }
    playing
}

fn reload_library_or_fallback(path: &std::path::Path, fallback: Vec<Station>) -> Vec<Station> {
    if !path.exists() {
        return fallback;
    }
    JsonStationRepository::open(path).map_or(fallback, |repo| repo.list())
}

fn reopen_main_window_if_needed(cx: &mut App) {
    if let Some(window) = cx.windows().first().copied() {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        cx.activate(true);
        return;
    }
    let Some(launch) = cx.try_global::<AppLaunchContext>().cloned() else {
        return;
    };
    let library = reload_library_or_fallback(&launch.path, launch.library);
    let opening = open_main_window(cx, launch.path, library, launch.featured, |_, _, _| {});
    cx.spawn(async move |_| {
        if let Err(error) = opening.await {
            tracing::error!(%error, "could not reopen ShoutKit window");
        }
    })
    .detach();
    cx.activate(true);
}

/// Run `f` on the open window once the current event is done with it.
///
/// A menu item or shortcut arrives while its window is being updated, and GPUI
/// refuses to update that window again from inside, without saying so.
fn with_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        if let Some(window) = cx.windows().first().copied() {
            let _ = window.update(cx, |_, window, cx| f(window, cx));
        }
    });
}

fn ensure_window_and_update(cx: &mut App, f: fn(&mut Desktop, &mut Window, &mut Context<Desktop>)) {
    if cx.windows().is_empty() {
        let Some(launch) = cx.try_global::<AppLaunchContext>().cloned() else {
            return;
        };
        let library = reload_library_or_fallback(&launch.path, launch.library);
        let opening = open_main_window(
            cx,
            launch.path,
            library,
            launch.featured,
            move |desktop, window, cx| {
                desktop.update(cx, |desktop, cx| f(desktop, window, cx));
            },
        );
        cx.spawn(async move |_| {
            if let Err(error) = opening.await {
                tracing::error!(%error, "could not reopen ShoutKit window");
            }
        })
        .detach();
        cx.activate(true);
        return;
    }
    let Some(entity) = cx
        .try_global::<DesktopWindow>()
        .and_then(|global| global.0.upgrade())
    else {
        return;
    };
    with_window(cx, move |window, cx| {
        entity.update(cx, |desktop, cx| f(desktop, window, cx));
    });
}

fn register_menu_actions(cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-q", QuitApp, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOtherApps, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-d", ToggleSaved, None),
        KeyBinding::new("cmd-1", ShowDiscover, None),
        KeyBinding::new("cmd-2", ShowRecent, None),
        KeyBinding::new("cmd-3", ShowLibrary, None),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-q", QuitApp, None),
        KeyBinding::new("ctrl-w", CloseWindow, None),
        KeyBinding::new("ctrl-d", ToggleSaved, None),
        KeyBinding::new("ctrl-1", ShowDiscover, None),
        KeyBinding::new("ctrl-2", ShowRecent, None),
        KeyBinding::new("ctrl-3", ShowLibrary, None),
    ]);

    cx.on_action(|_: &OpenSettings, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::General, window, cx);
        });
    });
    cx.on_action(|_: &OpenAbout, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::About, window, cx);
        });
    });
    cx.on_action(|_: &OpenLicenses, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::Licenses, window, cx);
        });
    });
    cx.on_action(|_: &CheckForUpdates, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::About, window, cx);
            desktop.check_for_updates(cx);
        });
    });
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOtherApps, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
    cx.on_action(|_: &MinimizeWindow, cx| {
        with_window(cx, |window, _| window.minimize_window());
    });
    cx.on_action(|_: &ZoomWindow, cx| {
        with_window(cx, |window, _| window.zoom_window());
    });
    cx.on_action(|_: &CloseWindow, cx| {
        if let Some(desktop) = cx
            .try_global::<DesktopWindow>()
            .map(|global| global.0.clone())
            && hide_instead_of_close(&desktop, cx)
        {
            return;
        }
        with_window(cx, |window, _| window.remove_window());
    });
    cx.on_action(|_: &RevealLogFile, cx| {
        ensure_window_and_update(cx, |desktop, _, cx| desktop.reveal_log_file(cx));
    });
    cx.on_action(|_: &ExportDiagnostics, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::Diagnostics, window, cx);
            desktop.export_diagnostics_dialog(window, cx);
        });
    });
    cx.on_action(|_: &ShowDiscover, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.switch(Tab::Discover, window, cx);
        });
    });
    cx.on_action(|_: &ShowRecent, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.switch(Tab::Recent, window, cx);
        });
    });
    cx.on_action(|_: &ShowLibrary, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.switch(Tab::Library, window, cx);
        });
    });
    cx.on_action(|_: &TogglePlayback, cx| {
        ensure_window_and_update(cx, |desktop, _, cx| desktop.toggle(cx));
    });
    cx.on_action(|_: &PreviousStation, cx| {
        ensure_window_and_update(cx, |desktop, _, cx| desktop.step(false, cx));
    });
    cx.on_action(|_: &NextStation, cx| {
        ensure_window_and_update(cx, |desktop, _, cx| desktop.step(true, cx));
    });
    cx.on_action(|_: &ToggleSaved, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| desktop.toggle_saved(window, cx));
    });
    cx.on_action(|_: &ToggleGlass, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.toggle_window_glass(window, cx);
        });
    });
    cx.on_action(|_: &ToggleTitlebar, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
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
    let quit_on_close = !cfg!(target_os = "macos");
    run_with_close_policy(path, library, featured, quit_on_close, on_open);
}

pub(crate) fn run_with_close_policy(
    path: PathBuf,
    library: Vec<Station>,
    featured: Vec<Station>,
    quit_on_close: bool,
    on_open: impl FnOnce(Entity<Desktop>, &mut Window, &mut App) + 'static,
) {
    let app = gpui_platform::application().with_assets(view::Icons);
    app.on_reopen(|cx| {
        reopen_main_window_if_needed(cx);
    });
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        let initial_config = FileStore::from_env().load_config_or_default();
        cx.set_window_appearance(window_appearance_override(initial_config.appearance));
        let initial_dark = resolve_is_dark(initial_config.appearance, cx.window_appearance());
        apply_theme(initial_dark, None, cx);
        cx.set_global(AppLaunchContext {
            path: path.clone(),
            library: library.clone(),
            featured: featured.clone(),
        });
        register_menu_actions(cx);
        cx.set_menus(app_menus());
        cx.on_window_closed(move |cx, _| {
            if quit_on_close && cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let opening = open_main_window(cx, path, library, featured, on_open);
        cx.spawn(async move |_| {
            if let Err(error) = opening.await {
                tracing::error!(error = %format!("{error:#}"), "could not open the ShoutKit window");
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
    fn resolve_is_dark_respects_mode_and_system_appearance() {
        assert!(!resolve_is_dark(
            AppearanceMode::System,
            WindowAppearance::Light
        ));
        assert!(resolve_is_dark(
            AppearanceMode::System,
            WindowAppearance::Dark
        ));
        assert!(resolve_is_dark(
            AppearanceMode::System,
            WindowAppearance::VibrantDark
        ));
        assert!(!resolve_is_dark(
            AppearanceMode::Light,
            WindowAppearance::Dark
        ));
        assert!(resolve_is_dark(
            AppearanceMode::Dark,
            WindowAppearance::Light
        ));
        assert_eq!(window_appearance_override(AppearanceMode::System), None);
        assert_eq!(
            window_appearance_override(AppearanceMode::Light),
            Some(WindowAppearance::Light)
        );
        assert_eq!(
            window_appearance_override(AppearanceMode::Dark),
            Some(WindowAppearance::Dark)
        );
    }

    #[test]
    fn bookmark_keeps_other_library_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("stations.json");
        let picks = directory::featured()?;
        change_library(&path, picks[0].clone(), true)?;
        JsonStationRepository::open(&path)?.add(picks[1].clone())?;
        let (remaining, _) = change_library(&path, picks[0].clone(), false)?;
        assert!(remaining.contains(&picks[1]));
        assert!(!remaining.contains(&picks[0]));
        assert_eq!(JsonStationRepository::open(&path)?.list(), remaining);
        Ok(())
    }

    #[test]
    fn a_library_that_cannot_be_read_is_reported_and_kept() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("stations.json");

        std::fs::write(&path, "not json")?;
        let (library, problem) = open_library(&path);
        assert_eq!(library.len(), 1, "a new library starts with one station");
        assert!(problem.is_some_and(|error| error.to_string().contains("moved aside")));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("stations.json.bak"))?,
            "not json"
        );

        let newer = r#"{"version":99,"stations":[]}"#;
        std::fs::write(&path, newer)?;
        let (library, problem) = open_library(&path);
        assert!(library.is_empty());
        assert!(problem.is_some());
        assert!(change_library(&path, directory::featured()?[0].clone(), true).is_err());
        assert_eq!(std::fs::read_to_string(&path)?, newer);
        Ok(())
    }

    #[test]
    fn undo_puts_the_same_entry_back_where_it_was() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("stations.json");
        let picks = directory::featured()?;
        for station in &picks[..3] {
            change_library(&path, station.clone(), true)?;
        }
        let before = JsonStationRepository::open(&path)?.list();
        // The same stream under the name a search would give it.
        let found = Station::new("Another Name", picks[1].url.as_ref(), "Other")
            .map_err(anyhow::Error::msg)?;
        let (_, removed) = change_library(&path, found, false)?;
        let (index, station) = removed.ok_or_else(|| anyhow::anyhow!("nothing was removed"))?;
        assert_eq!(station, picks[1]);
        assert_eq!(before[index], station);
        assert_eq!(restore_to_library(&path, index, station)?, before);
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

    #[test]
    fn reload_library_or_fallback_reads_latest_edits_from_disk() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("stations.json");
        let picks = directory::featured()?;
        change_library(&path, picks[0].clone(), true)?;

        let stale = vec![picks[1].clone()];
        let reloaded = reload_library_or_fallback(&path, stale.clone());
        assert!(reloaded.contains(&picks[0]));
        assert!(!reloaded.contains(&picks[1]));

        let missing = dir.path().join("does-not-exist.json");
        let fallback = reload_library_or_fallback(&missing, stale.clone());
        assert_eq!(fallback, stale);
        assert!(!missing.exists());
        Ok(())
    }
}
