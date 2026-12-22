//! Platform-neutral ShoutKit core library (MIT).
//!
//! Intentionally depends only on `std`, `serde`, `serde_json`, and `url` —
//! never on GPUI, GTK, `mpv`, `curl`, or OS-specific APIs — so `radio-slate`
//! (CLI, tray, ShoutKit GPUI) and mobile clients (iOS Swift & Android Kotlin
//! via `shoutkit-core-ffi`) share one tested implementation.

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests may assert with unwrap/expect"
    )
)]

pub mod artwork;
pub mod audio_levels;
pub mod directory;
pub mod metadata;
pub mod playback;
