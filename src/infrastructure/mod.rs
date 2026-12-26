pub mod audio_player;
pub mod diagnostics;
pub mod import_export;
pub mod in_memory_store;
pub mod json_store;
#[cfg(target_os = "linux")]
pub mod mpris;
mod mpv_control;
#[cfg(target_os = "linux")]
pub mod notifications;
pub mod output;
pub mod playlist;
pub mod process;
pub mod redact;
pub mod station_entries;
pub mod storage;
pub mod telemetry;
pub mod updates;

pub use audio_player::{AudioPlayback, HttpAudioPlayer, PlayerExit};
pub use diagnostics::{
    DEFAULT_DIAGNOSTIC_LOG_BYTES, DiagnosticsContext, build_diagnostics_report,
    detect_audio_backends, reveal_in_file_manager, sanitize_diagnostic_text,
};
pub use import_export::{
    ImportReport, export_to_m3u, export_to_path, import_from_path, parse_m3u, parse_pls,
};
pub use in_memory_store::InMemoryStationRepository;
pub use json_store::{JsonStationRepository, SkippedStation};
#[cfg(target_os = "linux")]
pub use mpris::{MprisCommand, MprisHandle, spawn_mpris_service};
#[cfg(target_os = "linux")]
pub use notifications::{send_now_playing, send_stopped};
pub use output::{BufferedSink, FileSink, OutputSink, StdoutSink};
pub use process::has_audio_player;
pub use redact::redact_url;
pub use station_entries::SkippedEntry;
pub use telemetry::{
    LOG_FILE_NAME, MAX_LOG_BYTES, ROTATED_LOG_FILE_NAME, init_tracing, log_file_path,
    read_recent_logs, read_recent_logs_from,
};
pub use updates::{
    RELEASES_API_URL, ReleaseAsset, ReleaseInfo, ReleaseVersion, UpdateCheckState,
    evaluate_releases_json, parse_sha256_manifest,
};
