#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod artwork;
mod directory;
mod player;
mod view;

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::Result;
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Image, ImageFormat, ScrollStrategy, Task,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions, prelude::*, px, size,
};
use gpui_component::{
    Root, Theme, ThemeMode,
    input::{InputEvent, InputState},
};
use radio_slate::{
    config::FileStore,
    core::metadata::AudioTrackInfo,
    domain::{PlaybackState, Station, StationRepository},
    infrastructure::{HttpAudioPlayer, JsonStationRepository},
};
#[cfg(target_os = "linux")]
use radio_slate::{
    infrastructure::{MprisCommand, MprisHandle, spawn_mpris_service},
    ui::quit_signals::{QuitSignals, exit_status},
};

use player::Player;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Discover,
    Library,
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
    tab: Tab,
    path: PathBuf,
    library: Vec<Station>,
    featured: Vec<Station>,
    rows: Vec<Station>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    input: Entity<InputState>,
    search: Option<DirectorySearch>,
    popular_fetch: Option<DirectorySearch>,
    showing_results: bool,
    message: Option<String>,
    default_artwork: Arc<Image>,
    artwork_manager: artwork::ArtworkManager,
    now_playing: Option<AudioTrackInfo>,
    fetch_album_artwork: bool,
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
                        if this.artwork_manager.poll() {
                            cx.notify();
                        }
                        if let Some(error) = this.player.poll() {
                            this.message = Some(error.to_string());
                            cx.notify();
                        }
                        if this.state != this.player.state() {
                            this.sync(cx);
                        }
                        this.sync_track(cx);
                        this.prefetch_visible_favicons();
                        #[cfg(target_os = "linux")]
                        for command in rx.try_iter() {
                            this.command(command, cx);
                        }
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

        let fetch_album_artwork = FileStore::from_env()
            .load_config_or_default()
            .fetch_album_artwork;
        let popular_fetch = (featured.len() > 1)
            .then(|| {
                directory::Search::top_stations()
                    .ok()
                    .map(DirectorySearch::Reading)
            })
            .flatten();

        Self {
            player: Player::new(featured[0].clone()),
            state: PlaybackState::Stopped,
            #[cfg(target_os = "linux")]
            mpris,
            tab: Tab::Discover,
            path,
            library,
            rows: featured.clone(),
            featured,
            scroll: UniformListScrollHandle::new(),
            focus,
            input,
            search: None,
            popular_fetch,
            showing_results: false,
            message: None,
            default_artwork: Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                include_bytes!("../../assets/dial.svg").to_vec(),
            )),
            artwork_manager: artwork::ArtworkManager::default(),
            now_playing: None,
            fetch_album_artwork,
        }
    }

    fn shutdown(&mut self) {
        self.search = None;
        self.popular_fetch = None;
        self.artwork_manager.cancel_all();
        let _ = self.player.stop();
    }

    fn sync_track(&mut self, cx: &mut Context<Self>) {
        let track = if self.player.active() {
            self.player.current_track()
        } else {
            None
        };
        if track == self.now_playing {
            return;
        }
        self.now_playing = track;
        if self.fetch_album_artwork
            && let Some(track) = &self.now_playing
        {
            self.artwork_manager.request_album_art(track);
        } else {
            self.artwork_manager.clear_album_art();
        }
        cx.notify();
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
        cx.notify();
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
            self.player.play(self.player.current.clone())
        } else {
            self.now_playing = None;
            self.artwork_manager.clear_album_art();
            self.player.stop()
        };
        self.message = result.err().map(|e| e.to_string());
        self.sync(cx);
    }

    pub(crate) fn tune(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(station) = self.rows.get(index) else {
            return;
        };
        self.now_playing = None;
        self.artwork_manager.clear_album_art();
        if let Some(favicon) = &station.favicon {
            self.artwork_manager.request_station_favicon(favicon);
        }
        self.message = self
            .player
            .play(station.clone())
            .err()
            .map(|e| e.to_string());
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
        self.tab = tab;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.focus.focus(window, cx);
        self.filter(cx);
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        // Cancel the old request before updating the rows for the new filter.
        self.search = None;
        self.showing_results = false;
        self.message = None;
        let text = self.input.read(cx).value().trim().to_lowercase();
        let source = match self.tab {
            Tab::Discover => &self.featured,
            Tab::Library => &self.library,
        };
        self.rows = source
            .iter()
            .filter(|s| {
                s.name.to_lowercase().contains(&text) || s.genre.to_lowercase().contains(&text)
            })
            .cloned()
            .collect();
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
        if self.tab == Tab::Library || self.search.is_some() {
            return;
        }
        self.showing_results = true;
        self.rows.clear();
        self.message = None;
        match directory::Search::start(&query) {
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
            Ok(rows) => self.rows = rows,
            Err(_) => {
                self.message =
                    Some("Radio Browser unavailable. Check your connection and try again.".into());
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
                // Offline or Radio Browser unavailable: keep the bundled starter dial silently.
                self.popular_fetch = None;
            }
        }
    }

    fn finish_popular(&mut self, result: Result<Vec<Station>>, cx: &mut Context<Self>) {
        self.popular_fetch = None;
        let Ok(popular) = result else {
            return;
        };
        if popular.is_empty() {
            return;
        }
        // Keep the bundled starter picks at the top, followed by live popular stations
        // (with Radio Browser favicons) deduplicated by URL.
        let mut combined = self.featured.clone();
        for station in popular {
            if !combined.iter().any(|s| s.url == station.url) {
                combined.push(station);
            }
        }
        self.featured = combined;
        if self.tab == Tab::Discover
            && !self.showing_results
            && self.search.is_none()
            && self.input.read(cx).value().trim().is_empty()
        {
            self.rows = self.featured.clone();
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
    let path = JsonStationRepository::default_path()?;
    let repo = JsonStationRepository::open(&path)?;
    if let Some(warning) = repo.skipped_warning() {
        eprintln!("{warning}");
    }
    run(path, repo.list(), directory::featured()?, |_, _, _| {});
    Ok(())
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
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(960.), px(666.)), cx);
            #[cfg(target_os = "linux")]
            let chrome = gpui_component::TitleBar::window_options();
            #[cfg(not(target_os = "linux"))]
            let chrome = WindowOptions::default();
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(720.), px(510.))),
                    app_id: Some("shoutkit".into()),
                    ..chrome
                },
                move |window, cx| {
                    window.set_window_title("ShoutKit");
                    let desktop = cx.new(|cx| Desktop::new(path, library, featured, window, cx));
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
}
