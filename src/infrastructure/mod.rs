#[allow(
    clippy::unwrap_used,
    reason = "player mutex lock().unwrap() panics if the mutex is poisoned; the tray/player lifecycle change recovers the guard instead"
)]
pub mod audio_player;
pub mod import_export;
pub mod in_memory_store;
pub mod json_store;
#[allow(
    clippy::unwrap_used,
    reason = "MPRIS state mutex lock().unwrap() panics if the mutex is poisoned; the tray/player lifecycle change recovers the guard instead"
)]
pub mod mpris;
pub mod notifications;
pub mod output;

pub use audio_player::{AudioPlayback, HttpAudioPlayer};
pub use import_export::{export_to_m3u, export_to_path, import_from_path, parse_m3u, parse_pls};
pub use in_memory_store::InMemoryStationRepository;
pub use json_store::JsonStationRepository;
pub use mpris::{MprisCommand, MprisHandle, spawn_mpris_service};
pub use notifications::{send_now_playing, send_stopped};
pub use output::{BufferedSink, FileSink, OutputSink, StdoutSink};
