//! Structured logging and diagnostic telemetry via `tracing`.

use tracing_subscriber::EnvFilter;

/// Initialize process-wide structured logging once.
///
/// Honors `RUST_LOG` when present; otherwise defaults to debug-level crate
/// logs when `verbose` is true or `warn` during normal CLI/desktop runs.
pub fn init_tracing(verbose: bool) {
    let default_directive = if verbose {
        "radio_slate=debug,shoutkit=debug,info"
    } else {
        "warn"
    };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_directive));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_writer(std::io::stderr)
        .try_init();
}
