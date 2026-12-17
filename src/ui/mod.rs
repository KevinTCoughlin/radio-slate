pub mod cli;
mod metadata;
pub mod quit_signals;
mod shortcuts;
pub mod tray;

pub use cli::run;
pub use tray::run_tray;
