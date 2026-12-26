use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use gtk::glib;
use gtk::prelude::*;
use libappindicator::{AppIndicator, AppIndicatorStatus};

use crate::application::{AudioPlayback, PlaybackService};
use crate::domain::{PlaybackError, PlaybackState, Station, StationRepository};
use crate::infrastructure::notifications::notify;
use crate::infrastructure::{
    HttpAudioPlayer, JsonStationRepository, MprisCommand, MprisHandle, curl_resolver,
    send_now_playing, send_stopped, spawn_mpris_service,
};
use crate::ui::metadata::{
    StationMetadata, format_metadata, parse_bitrate_from_url, parse_stream_title,
};
use crate::ui::quit_signals::{exit_status, quit_gtk_on_signals};
use crate::ui::settings;
use crate::ui::shortcuts::{ShortcutAction, shortcut_action_for_key};

pub fn tray_toggle_label(state: &PlaybackState) -> &'static str {
    match state {
        PlaybackState::Stopped => "Play KEXP",
        PlaybackState::Buffering(_) | PlaybackState::Playing(_) => "Stop KEXP",
    }
}

pub fn toggle_tray_playback<R: StationRepository, P: AudioPlayback>(
    service: &mut PlaybackService<R, P>,
) -> Result<PlaybackState, PlaybackError> {
    service.reconcile_playback();
    if service.selected_station().is_none() {
        service.select_default_station()?;
    }

    service.toggle_selected()
}

struct TrayState {
    service: PlaybackService<JsonStationRepository, HttpAudioPlayer>,
}

fn recover_lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn send_notification(summary: &str, body: &str) {
    notify(summary, body);
}

fn metadata_for_station(station: &Station) -> StationMetadata {
    let mut metadata = parse_stream_title(&station.name).unwrap_or_default();
    metadata.bitrate_kbps = parse_bitrate_from_url(&station.url);
    metadata
}

fn current_station(
    service: &PlaybackService<JsonStationRepository, HttpAudioPlayer>,
) -> Option<Station> {
    let selection = service.selected_station()?;
    service.preview_station(selection.station_id())
}

fn playing(state: &PlaybackState) -> bool {
    matches!(
        state,
        PlaybackState::Playing(_) | PlaybackState::Buffering(_)
    )
}

fn menu_label(station: Option<&Station>, active: bool) -> String {
    match (station, active) {
        (Some(station), true) => format!("Pause {}", station.name),
        (Some(station), false) => format!("Play {}", station.name),
        (None, _) => "Play".to_string(),
    }
}

fn apply_menu(
    service: &PlaybackService<JsonStationRepository, HttpAudioPlayer>,
    toggle: &gtk::MenuItem,
    metadata: &gtk::MenuItem,
) {
    let station = current_station(service);
    let active = playing(&service.playback_state());
    toggle.set_label(&menu_label(station.as_ref(), active));
    if active && let Some(station) = station.as_ref() {
        let text = format_metadata(&metadata_for_station(station));
        metadata.set_label(&format!("Metadata: {text}"));
        return;
    }
    metadata.set_label("Metadata: unavailable");
}

fn sync_mpris(
    service: &PlaybackService<JsonStationRepository, HttpAudioPlayer>,
    handle: Option<&MprisHandle>,
) {
    let Some(handle) = handle else {
        return;
    };

    if playing(&service.playback_state())
        && let Some(station) = current_station(service)
    {
        handle.set_playing(&station.name, &station.url);
        return;
    }
    handle.set_stopped();
}

fn notify_started(service: &PlaybackService<JsonStationRepository, HttpAudioPlayer>) {
    let Some(station) = current_station(service) else {
        return;
    };
    let text = format_metadata(&metadata_for_station(&station));
    send_notification("radio-slate", &format!("Playing {} ({text})", station.name));
}

fn report_playback_failure() {
    eprintln!("playback spawn failed");
    send_notification("radio-slate", "Playback failed to start");
}

fn toggle_playback(state: &mut TrayState, toggle: &gtk::MenuItem, metadata: &gtk::MenuItem) {
    let was_playing = playing(&state.service.playback_state());
    match toggle_tray_playback(&mut state.service) {
        Ok(playback) => {
            apply_menu(&state.service, toggle, metadata);
            if playing(&playback) {
                notify_started(&state.service);
            } else if was_playing {
                send_notification("radio-slate", "Playback paused");
            }
        }
        Err(PlaybackError::NoStationsConfigured) => {
            apply_menu(&state.service, toggle, metadata);
        }
        Err(_) => {
            report_playback_failure();
            apply_menu(&state.service, toggle, metadata);
        }
    }
}

fn next_station(state: &mut TrayState, toggle: &gtk::MenuItem, metadata: &gtk::MenuItem) {
    state.service.reconcile_playback();
    match state.service.play_next() {
        Ok(_) => {
            apply_menu(&state.service, toggle, metadata);
            notify_started(&state.service);
        }
        Err(PlaybackError::NoStationsConfigured) => {}
        Err(_) => {
            report_playback_failure();
            apply_menu(&state.service, toggle, metadata);
        }
    }
}

fn refresh_if_player_exited(
    state: &mut TrayState,
    toggle: &gtk::MenuItem,
    metadata: &gtk::MenuItem,
    handle: Option<&MprisHandle>,
) {
    let before = state.service.playback_state();
    let after = state.service.reconcile_playback();
    if before != after {
        apply_menu(&state.service, toggle, metadata);
        sync_mpris(&state.service, handle);
    }
    // Reconnects ran out or the player could not be started: say so
    // rather than going quiet. The message names the station, not its URL.
    if let Some(error) = state.service.take_playback_error() {
        eprintln!("radio-slate: playback stopped: {error}");
        send_notification("radio-slate", &format!("Playback stopped: {error}"));
    }
}

pub fn run_tray() -> anyhow::Result<()> {
    gtk::init().map_err(|_| anyhow::anyhow!("GTK initialization failed"))?;

    let store_path = JsonStationRepository::default_path()?;
    let repository = JsonStationRepository::open(&store_path)?;
    if let Some(warning) = repository.skipped_warning() {
        eprintln!("radio-slate: warning: {warning}");
    }
    let mut service = PlaybackService::new(repository, HttpAudioPlayer::new(), curl_resolver());
    let config = settings::load();
    if let Some(warning) = settings::apply(&config, &mut service) {
        eprintln!("radio-slate: warning: {warning}");
    }
    let initial_label = current_station(&service).map_or_else(
        || "Play".to_string(),
        |station| format!("Play {}", station.name),
    );

    let state = Arc::new(Mutex::new(TrayState { service }));

    // --- MPRIS D-Bus service -------------------------------------------
    // An unbounded channel keeps D-Bus callbacks non-blocking without dropping
    // commands when clients issue bursts faster than the GTK polling interval.
    let (mpris_cmd_tx, mpris_cmd_rx) = std::sync::mpsc::channel::<MprisCommand>();
    let mpris_handle = spawn_mpris_service(mpris_cmd_tx);
    let mpris_handle_arc = mpris_handle.map(Arc::new);

    let mut indicator = AppIndicator::new("radio-slate", &config.tray_icon);
    indicator.set_status(AppIndicatorStatus::Active);

    let mut menu = gtk::Menu::new();
    let toggle = gtk::MenuItem::with_label(&initial_label);
    let next = gtk::MenuItem::with_label("Next Station");
    let metadata = gtk::MenuItem::with_label("Metadata: unavailable");
    metadata.set_sensitive(false);
    let quit = gtk::MenuItem::with_label("Quit");

    let state_for_click = Arc::clone(&state);
    let toggle_for_click = toggle.clone();
    let metadata_for_click = metadata.clone();
    let mpris_for_click = mpris_handle_arc.clone();
    toggle.connect_activate(move |_| {
        let mut state = recover_lock(&state_for_click);
        toggle_playback(&mut state, &toggle_for_click, &metadata_for_click);
        sync_mpris(&state.service, mpris_for_click.as_deref());
    });

    let state_for_next = Arc::clone(&state);
    let toggle_for_next = toggle.clone();
    let metadata_for_next = metadata.clone();
    let mpris_for_next = mpris_handle_arc.clone();
    next.connect_activate(move |_| {
        let mut state = recover_lock(&state_for_next);
        next_station(&mut state, &toggle_for_next, &metadata_for_next);
        sync_mpris(&state.service, mpris_for_next.as_deref());
    });

    let state_for_key = Arc::clone(&state);
    let toggle_for_key = toggle.clone();
    let metadata_for_key = metadata.clone();
    let mpris_for_key = mpris_handle_arc.clone();
    menu.connect_key_press_event(move |_, event| {
        if let Some(key_name) = event.keyval().name().as_deref()
            && let Some(action) = shortcut_action_for_key(key_name)
        {
            let mut state = recover_lock(&state_for_key);
            match action {
                ShortcutAction::TogglePlayback => {
                    toggle_playback(&mut state, &toggle_for_key, &metadata_for_key);
                }
                ShortcutAction::NextStation => {
                    next_station(&mut state, &toggle_for_key, &metadata_for_key);
                }
            }
            sync_mpris(&state.service, mpris_for_key.as_deref());
        }
        glib::Propagation::Proceed
    });

    quit.connect_activate(|_| gtk::main_quit());

    menu.append(&toggle);
    menu.append(&next);
    menu.append(&metadata);
    menu.append(&gtk::SeparatorMenuItem::new());
    menu.append(&quit);
    menu.show_all();
    indicator.set_menu(&mut menu);

    let toggle_from_mpris = toggle.clone();
    let metadata_from_mpris = metadata.clone();
    let state_for_mpris = Arc::clone(&state);
    let mpris_handle_poll = mpris_handle_arc.clone();
    glib::timeout_add_local(Duration::from_millis(100), move || {
        {
            let mut state = recover_lock(&state_for_mpris);
            refresh_if_player_exited(
                &mut state,
                &toggle_from_mpris,
                &metadata_from_mpris,
                mpris_handle_poll.as_deref(),
            );
        }
        while let Ok(cmd) = mpris_cmd_rx.try_recv() {
            match cmd {
                MprisCommand::Play => {
                    let mut state = recover_lock(&state_for_mpris);
                    state.service.reconcile_playback();
                    if !playing(&state.service.playback_state()) {
                        match toggle_tray_playback(&mut state.service) {
                            Ok(playback) if playing(&playback) => {
                                apply_menu(
                                    &state.service,
                                    &toggle_from_mpris,
                                    &metadata_from_mpris,
                                );
                                sync_mpris(&state.service, mpris_handle_poll.as_deref());
                                if let Some(station) = current_station(&state.service) {
                                    send_now_playing(&station.name);
                                }
                            }
                            Ok(_) => {
                                apply_menu(
                                    &state.service,
                                    &toggle_from_mpris,
                                    &metadata_from_mpris,
                                );
                            }
                            Err(_) => report_playback_failure(),
                        }
                    }
                }
                MprisCommand::Stop | MprisCommand::Pause => {
                    let mut state = recover_lock(&state_for_mpris);
                    if state.service.stop().is_ok() {
                        apply_menu(&state.service, &toggle_from_mpris, &metadata_from_mpris);
                        sync_mpris(&state.service, mpris_handle_poll.as_deref());
                        send_stopped();
                    }
                }
                MprisCommand::Toggle => {
                    let _ = toggle_from_mpris.activate();
                }
                MprisCommand::Quit => gtk::main_quit(),
            }
        }
        glib::ControlFlow::Continue
    });

    // The tray has no volume control, so silence would look like a fault.
    if config.volume_percent == 0 {
        eprintln!("radio-slate: warning: playing silently, because the saved volume is 0");
        send_notification(
            "radio-slate",
            "The saved volume is 0, so stations play silently. Turn it up in ShoutKit.",
        );
    }

    if config.tray_autoplay {
        let mut state = recover_lock(&state);
        toggle_playback(&mut state, &toggle, &metadata);
        sync_mpris(&state.service, mpris_handle_arc.as_deref());
    }

    // SIGTERM, SIGINT and SIGHUP quit the loop like the Quit item, so the
    // player is stopped below rather than left playing.
    let quit_signal = quit_gtk_on_signals();

    gtk::main();
    let mut state = recover_lock(&state);
    let _ = state.service.stop();
    match quit_signal.load(std::sync::atomic::Ordering::SeqCst) {
        0 => Ok(()),
        signal => std::process::exit(exit_status(signal)),
    }
}
