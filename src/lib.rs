#![cfg_attr(
    test,
    allow(
        clippy::todo,
        reason = "unit tests may leave an unfinished case marked with todo!"
    )
)]

pub mod application;
pub mod config;
pub mod core;
pub mod domain;
pub mod infrastructure;
pub mod ui;
