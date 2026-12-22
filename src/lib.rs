#![cfg_attr(
    test,
    allow(
        clippy::todo,
        reason = "unit tests may leave an unfinished case marked with todo!"
    )
)]

pub use shoutkit_core as core;

// Keep the security-pinned glib version explicitly referenced on Linux so
// `unused_dependencies` stays clean (see `deny.toml`).
#[cfg(target_os = "linux")]
use glib as _;

pub mod application;
pub mod config;
pub mod domain;
pub mod infrastructure;
pub mod ui;
