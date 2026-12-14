pub mod cli;
mod metadata;
mod shortcuts;
#[allow(
    clippy::unwrap_used,
    reason = "tray lock().unwrap() and the seeded KEXP station unwrap panic on a poisoned mutex or a failed constant; the tray lifecycle change removes both"
)]
pub mod tray;

pub use cli::run;
pub use tray::run_tray;
