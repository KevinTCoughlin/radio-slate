pub mod cli;
#[cfg(target_os = "linux")]
mod metadata;
#[cfg(target_os = "linux")]
pub mod quit_signals;
mod settings;
#[cfg(target_os = "linux")]
mod shortcuts;
#[cfg(target_os = "linux")]
pub mod tray;

pub use cli::run;
#[cfg(target_os = "linux")]
pub use tray::run_tray;
