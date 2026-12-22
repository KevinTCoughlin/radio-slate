//! Platform-neutral ShoutKit core logic.
//!
//! This module intentionally depends only on `std`, `serde`, `serde_json`, and
//! `url` — never on GPUI, GTK, `mpv`, `curl`, or OS-specific APIs — so it can
//! be extracted into a standalone `shoutkit-core` crate (and exposed to iOS and
//! Android via UniFFI) without untangling desktop or CLI infrastructure.

pub mod artwork;
pub mod metadata;
pub mod playback;
