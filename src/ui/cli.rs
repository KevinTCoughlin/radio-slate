use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use serde_json::json;

use crate::application::{AudioPlayback, PlaybackService};
use crate::domain::{PlaybackState, Station, StationRepository, station_name_from_url};
use crate::infrastructure::station_entries::skipped_lines;
use crate::infrastructure::{
    HttpAudioPlayer, JsonStationRepository, curl_resolver, export_to_path, import_from_path,
    init_tracing,
};
#[cfg(unix)]
use crate::ui::quit_signals::{QuitSignals, exit_status};
#[cfg(target_os = "linux")]
use crate::ui::run_tray;
use crate::ui::settings;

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
    import: Option<PathBuf>,

    /// Export all stations to a file (.json, .m3u, or .m3u8).
    #[arg(long, value_name = "FILE")]
    export: Option<PathBuf>,

    /// Enable structured debug logging on stderr (or configure via RUST_LOG).
    #[arg(short, long, default_value_t = false)]
    verbose: bool,
}

fn write_stdout(text: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

/// Run the command line and return the status to exit with. Nothing below
/// exits the process, so destructors always run and no player is left behind.
pub fn run() -> ExitCode {
    let args = CliArgs::parse();
    init_tracing(args.verbose);
    match execute(&args) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn execute(args: &CliArgs) -> Result<ExitCode> {
    if args.tray {
        return start_tray();
    }

    let store_path = JsonStationRepository::default_path()
        .context("could not determine station library path")?;
    let mut repository =
        JsonStationRepository::open(&store_path).context("failed to open station library")?;
    if let Some(warning) = repository.skipped_warning() {
        eprintln!("warning: {warning}");
    }
    edit_library(args, &mut repository)?;

    let mut service = PlaybackService::new(repository, HttpAudioPlayer::new(), curl_resolver());
    let config = settings::load();
    let warning = settings::apply(&config, &mut service);

    if let Some(path) = &args.output {
        let snapshot = service.snapshot(&PlaybackState::Stopped, None).to_json()?;
        std::fs::write(path, snapshot + "\n")
            .with_context(|| format!("failed to write output file '{}'", path.display()))?;
        return Ok(ExitCode::SUCCESS);
    }

    // Watched before mpv starts, so a signal at any point stops it.
    #[cfg(unix)]
    let quit_signals = args.play.then(QuitSignals::install);

    if args.play {
        ensure!(
            service.selected_station().is_some(),
            "playback failed: no stations configured"
        );
        if let Some(warning) = warning {
            eprintln!("warning: {warning}");
        }
        if config.volume_percent == 0 {
            eprintln!("warning: playing silently, because the saved volume is 0");
        }
        service.play_selected().context("playback failed")?;
    }

    if let Err(error) = write_stdout(&summary(args, &service)) {
        let _ = service.stop();
        // A reader that has seen enough, such as `head`, is not an error.
        if error.kind() == io::ErrorKind::BrokenPipe {
            return Ok(ExitCode::SUCCESS);
        }
        return Err(error).context("failed to write output");
    }

    if args.play {
        return wait_for_playback(
            &mut service,
            #[cfg(unix)]
            quit_signals.as_ref(),
        );
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(target_os = "linux")]
fn start_tray() -> Result<ExitCode> {
    run_tray().context("tray mode failed")?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(not(target_os = "linux"))]
fn start_tray() -> Result<ExitCode> {
    anyhow::bail!("tray mode is only available on Linux; use ShoutKit for desktop playback")
}

/// Do what `--add-station`, `--import` and `--export` ask, in that order.
fn edit_library(args: &CliArgs, repository: &mut JsonStationRepository) -> Result<()> {
    // In JSON mode stdout carries exactly one document, so these progress
    // messages go to stderr.
    let report = |message: String| {
        if args.format == OutputFormat::Json {
            eprintln!("{message}");
        } else {
            // The summary below fails the same way, and reports it. The other
            // actions asked for still have to happen.
            let _ = write_stdout(&format!("{message}\n"));
        }
    };

    if let Some(url) = &args.add_station {
        let name = args
            .name
            .clone()
            .unwrap_or_else(|| station_name_from_url(url));
        let genre = args.genre.as_deref().unwrap_or("imported");
        let station = Station::new(&name, url, genre).context("invalid station")?;
        let id = repository.add(station).context("failed to add station")?;
        report(format!("added station '{name}' ({id}) to library"));
    }

    if let Some(path) = &args.import {
        let imported = import_from_path(path).context("failed to read import file")?;
        if !imported.skipped.is_empty() {
            let count = imported.skipped.len();
            let noun = if count == 1 { "entry" } else { "entries" };
            eprintln!(
                "warning: skipped {count} invalid {noun} in '{}':{}",
                path.display(),
                skipped_lines(&imported.skipped),
            );
        }
        let n = imported.stations.len();
        let added = repository
            .add_many(imported.stations)
            .context("import failed")?;
        report(format!(
            "imported {added} of {n} stations (duplicates skipped)"
        ));
    }

    if let Some(path) = &args.export {
        let stations = repository.list();
        export_to_path(&stations, path).context("export failed")?;
        report(format!(
            "exported {} stations to '{}'",
            stations.len(),
            path.display()
        ));
    }
    Ok(())
}

/// What the command prints once it is ready.
fn summary<R: StationRepository, P: AudioPlayback>(
    args: &CliArgs,
    service: &PlaybackService<R, P>,
) -> String {
    let stations = service.list_stations();
    if args.format == OutputFormat::Json {
        let mut payload = json!({
            "ready": true,
            "stations_available": stations.len(),
            "default_station_selected": service.selected_station().is_some(),
            "playback_state": service.status_label(),
            "play_requested": args.play,
            "list_requested": args.list,
            "status_requested": args.status,
        });
        if args.list {
            payload["stations"] = json!(stations);
        }
        if args.status {
            payload["status"] = json!(service.status_label());
        }
        return format!("{payload}\n");
    }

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
}

/// Keep `service`, which owns the player's process, alive until playback ends
/// or a signal asks to quit.
fn wait_for_playback<R: StationRepository, P: AudioPlayback>(
    service: &mut PlaybackService<R, P>,
    #[cfg(unix)] quit_signals: Option<&QuitSignals>,
) -> Result<ExitCode> {
    loop {
        let state = service.reconcile_playback();
        // Checked after playback ends too: Ctrl-C reaches mpv as well, which
        // may have quit first.
        #[cfg(unix)]
        if let Some(signal) = quit_signals.and_then(QuitSignals::received) {
            let _ = service.stop();
            let status = u8::try_from(exit_status(signal)).unwrap_or(u8::MAX);
            return Ok(ExitCode::from(status));
        }
        if state == PlaybackState::Stopped {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    match service.take_playback_error() {
        Some(error) => Err(error).context("playback failed"),
        None => Ok(ExitCode::SUCCESS),
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::{CliArgs, summary, wait_for_playback};
    use crate::{
        application::{AudioPlayback, PlaybackService, PlayerExit, ReconnectPolicy},
        domain::{PlaybackError, Station},
        infrastructure::{InMemoryStationRepository, curl_resolver},
    };

    /// A player whose every stream fails at once.
    struct Broken;

    impl AudioPlayback for Broken {
        fn play_station(&self, _: &Station) -> Result<(), PlaybackError> {
            Ok(())
        }

        fn stop_playback(&self) -> Result<(), PlaybackError> {
            Ok(())
        }

        fn is_active(&self) -> bool {
            false
        }

        fn last_exit(&self) -> Option<PlayerExit> {
            Some(PlayerExit::Failed)
        }
    }

    fn service() -> PlaybackService<InMemoryStationRepository, Broken> {
        let station = Station::new("Echo", "https://a.test/live.mp3", "news").unwrap();
        let repository = InMemoryStationRepository::with_seed_stations(vec![station]);
        let mut service = PlaybackService::new(repository, Broken, curl_resolver())
            .with_reconnect_policy(ReconnectPolicy {
                max_reconnects: 0,
                ..ReconnectPolicy::default()
            });
        service.select_default_station().unwrap();
        service
    }

    #[test]
    fn summary_lists_stations_as_text_or_one_json_document() {
        let text = summary(
            &CliArgs::parse_from(["radio-slate", "--list", "--status"]),
            &service(),
        );
        assert!(text.contains("available stations: 1\n"), "{text}");
        assert!(text.contains("Echo | news | https://a.test/live.mp3\n"));
        assert!(text.ends_with("status: stopped\n"), "{text}");

        let json = summary(
            &CliArgs::parse_from(["radio-slate", "--list", "--format", "json"]),
            &service(),
        );
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["stations"][0]["name"], "Echo");
        assert_eq!(json["default_station_selected"], true);
        assert!(json.get("status").is_none());
    }

    #[test]
    fn playback_that_fails_is_an_error_not_an_exit() {
        let mut service = service();
        service.play_selected().unwrap();
        let error = wait_for_playback(
            &mut service,
            #[cfg(unix)]
            None,
        )
        .unwrap_err();
        assert_eq!(
            format!("{error:#}"),
            "playback failed: could not play Echo: no stream started"
        );
    }
}
