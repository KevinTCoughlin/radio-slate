use std::io::{self, Write};
use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use serde_json::json;

use crate::application::PlaybackService;
use crate::domain::{PlaybackState, Station, StationRepository, station_name_from_url};
use crate::infrastructure::station_entries::skipped_lines;
use crate::infrastructure::{
    FileSink, HttpAudioPlayer, JsonStationRepository, export_to_path, import_from_path,
    init_tracing,
};
#[cfg(target_os = "linux")]
use crate::ui::run_tray;
use crate::ui::settings;
#[cfg(unix)]
use crate::{
    infrastructure::AudioPlayback,
    ui::quit_signals::{QuitSignals, exit_status},
};

#[derive(Debug, Copy, Clone, PartialEq, Eq, ValueEnum)]
enum OutputFormat {
    Text,
    Json,
}

#[derive(Debug, Parser)]
#[command(name = "radio-slate", version, about)]
struct CliArgs {
    /// Play the default station until it ends or you press Ctrl-C.
    #[arg(long, default_value_t = false)]
    play: bool,

    /// List the stations in the library.
    #[arg(long, default_value_t = false)]
    list: bool,

    /// Print the playback state of this command, not of another running player.
    #[arg(long, default_value_t = false)]
    status: bool,

    /// How to print the result.
    #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
    format: OutputFormat,

    /// Start the GTK/AppIndicator tray (Linux only).
    #[arg(long, default_value_t = false)]
    tray: bool,

    /// Write a JSON playback snapshot to this file path instead of stdout.
    #[arg(long)]
    output: Option<PathBuf>,

    /// Add a station to the library by stream URL.
    /// Use --name and --genre to set metadata (both default to a value
    /// derived from the URL / "imported" if omitted).
    #[arg(long, value_name = "URL")]
    add_station: Option<String>,

    /// Name for the station added with --add-station.
    #[arg(long, requires = "add_station")]
    name: Option<String>,

    /// Genre for the station added with --add-station.
    #[arg(long, requires = "add_station")]
    genre: Option<String>,

    /// Import stations from a PLS, M3U/M3U8, or JSON file.
    #[arg(long, value_name = "FILE")]
    import: Option<std::path::PathBuf>,

    /// Export all stations to a file (.json, .m3u, or .m3u8).
    #[arg(long, value_name = "FILE")]
    export: Option<std::path::PathBuf>,

    /// Enable structured debug logging on stderr (or configure via RUST_LOG).
    #[arg(short, long, default_value_t = false)]
    verbose: bool,
}

/// Stop the player, then exit as `signal` asked.
#[cfg(unix)]
fn stop_and_exit<R: StationRepository, P: AudioPlayback>(
    service: &mut PlaybackService<R, P>,
    signal: i32,
) -> ! {
    let _ = service.stop();
    std::process::exit(exit_status(signal));
}

fn write_stdout(text: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

pub fn run() {
    let args = CliArgs::parse();
    init_tracing(args.verbose);

    if args.tray {
        #[cfg(target_os = "linux")]
        {
            if let Err(error) = run_tray() {
                eprintln!("tray mode failed: {error}");
                std::process::exit(1);
            }
            return;
        }
        #[cfg(not(target_os = "linux"))]
        {
            eprintln!("tray mode is only available on Linux; use ShoutKit for desktop playback");
            std::process::exit(1);
        }
    }

    // Resolve the persistent station store path.
    let store_path = match JsonStationRepository::default_path() {
        Ok(p) => p,
        Err(error) => {
            eprintln!("could not determine station library path: {error}");
            std::process::exit(1);
        }
    };

    // In JSON mode stdout carries exactly one document, so progress
    // messages for --add-station, --import and --export go to stderr.
    let json_output = args.format == OutputFormat::Json;
    let report = |message: String| {
        if json_output {
            eprintln!("{message}");
        } else {
            // The summary below fails the same way, and reports it. The other
            // actions asked for still have to happen.
            let _ = write_stdout(&format!("{message}\n"));
        }
    };

    let mut repository = match JsonStationRepository::open(&store_path) {
        Ok(r) => r,
        Err(error) => {
            eprintln!("failed to open station library: {error}");
            std::process::exit(1);
        }
    };
    if let Some(warning) = repository.skipped_warning() {
        eprintln!("warning: {warning}");
    }

    // --add-station
    if let Some(url) = &args.add_station {
        let name = args
            .name
            .clone()
            .unwrap_or_else(|| station_name_from_url(url));
        let genre = args.genre.clone().unwrap_or_else(|| "imported".to_string());
        match Station::new(&name, url, &genre) {
            Ok(station) => match repository.add(station) {
                Ok(id) => report(format!("added station '{name}' ({id}) to library")),
                Err(error) => {
                    eprintln!("failed to add station: {error}");
                    std::process::exit(1);
                }
            },
            Err(error) => {
                eprintln!("invalid station: {error}");
                std::process::exit(1);
            }
        }
    }

    // --import
    if let Some(import_path) = &args.import {
        match import_from_path(import_path) {
            Ok(imported) => {
                if !imported.skipped.is_empty() {
                    let count = imported.skipped.len();
                    let noun = if count == 1 { "entry" } else { "entries" };
                    eprintln!(
                        "warning: skipped {count} invalid {noun} in '{}':{}",
                        import_path.display(),
                        skipped_lines(&imported.skipped),
                    );
                }
                let n = imported.stations.len();
                match repository.add_many(imported.stations) {
                    Ok(added) => report(format!(
                        "imported {added} of {n} stations (duplicates skipped)"
                    )),
                    Err(error) => {
                        eprintln!("import failed: {error}");
                        std::process::exit(1);
                    }
                }
            }
            Err(error) => {
                eprintln!("failed to read import file: {error}");
                std::process::exit(1);
            }
        }
    }

    // --export
    if let Some(export_path) = &args.export {
        let stations = repository.list();
        match export_to_path(&stations, export_path) {
            Ok(()) => report(format!(
                "exported {} stations to '{}'",
                stations.len(),
                export_path.display()
            )),
            Err(error) => {
                eprintln!("export failed: {error}");
                std::process::exit(1);
            }
        }
    }

    let player = HttpAudioPlayer::new();
    let mut service = PlaybackService::new(repository, player);
    let config = settings::load();
    let warning = settings::apply(&config, &mut service);
    let default_selection = service.selected_station();

    if let Some(ref output_path) = args.output {
        match FileSink::create(output_path) {
            Ok(mut sink) => {
                if let Err(error) = service.emit_snapshot(&PlaybackState::Stopped, None, &mut sink)
                {
                    eprintln!("failed to write output snapshot: {error}");
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("failed to open output file: {error}");
                std::process::exit(1);
            }
        }
        return;
    }

    // Watched before mpv starts, so a signal at any point stops it.
    #[cfg(unix)]
    let quit_signals = args.play.then(QuitSignals::install);

    if args.play {
        if default_selection.is_none() {
            eprintln!("playback failed: no stations configured");
            std::process::exit(1);
        }
        if let Some(warning) = warning {
            eprintln!("warning: {warning}");
        }
        if config.volume_percent == 0 {
            eprintln!("warning: playing silently, because the saved volume is 0");
        }
        if let Err(error) = service.play_selected() {
            eprintln!("playback failed: {error}");
            std::process::exit(1);
        }
    }

    let summary = if args.format == OutputFormat::Json {
        let mut payload = json!({
            "ready": true,
            "stations_available": service.list_stations().len(),
            "default_station_selected": default_selection.is_some(),
            "playback_state": service.status_label(),
            "play_requested": args.play,
            "list_requested": args.list,
            "status_requested": args.status,
        });

        if args.list {
            payload["stations"] = json!(service.list_stations());
        }
        if args.status {
            payload["status"] = json!(service.status_label());
        }
        format!("{payload}\n")
    } else {
        let stations = service.list_stations();
        let mut text = format!(
            "radio-slate ready\navailable stations: {}\nplayback state: {}\n",
            stations.len(),
            service.status_label()
        );
        if args.list {
            for station in &stations {
                text += &format!("{} | {} | {}\n", station.name, station.genre, station.url);
            }
        }
        if args.status {
            text += &format!("status: {}\n", service.status_label());
        }
        text
    };
    if let Err(error) = write_stdout(&summary) {
        // `exit` runs no destructors, so stop the player first.
        let _ = service.stop();
        // A reader that has seen enough, such as `head`, is not an error.
        if error.kind() == io::ErrorKind::BrokenPipe {
            return;
        }
        eprintln!("failed to write output: {error}");
        std::process::exit(1);
    }

    // The player owns the child process and kills it on drop. Keep the
    // service alive until that process exits so `--play` is not stopped
    // by the command returning.
    //
    // On Unix also catch SIGTERM, SIGINT and SIGHUP and clean up before exit.
    if args.play {
        while matches!(
            service.reconcile_playback(),
            PlaybackState::Playing(_) | PlaybackState::Buffering(_)
        ) {
            #[cfg(unix)]
            if let Some(signal) = quit_signals.as_ref().and_then(QuitSignals::received) {
                stop_and_exit(&mut service, signal);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        // Ctrl-C reaches mpv too, which may have quit first.
        #[cfg(unix)]
        if let Some(signal) = quit_signals.as_ref().and_then(QuitSignals::received) {
            stop_and_exit(&mut service, signal);
        }
        if let Some(error) = service.take_playback_error() {
            eprintln!("playback failed: {error}");
            std::process::exit(1);
        }
    }
}
