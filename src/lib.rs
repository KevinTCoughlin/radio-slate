#![cfg_attr(
    test,
    allow(
        clippy::todo,
        reason = "unit tests may leave an unfinished case marked with todo!"
    )
)]

pub use shoutkit_core as core;

pub mod application;
pub mod config;
pub mod domain;
pub mod infrastructure;
pub mod ui;
