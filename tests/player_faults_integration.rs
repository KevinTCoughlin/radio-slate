#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    reason = "integration tests use unwrap to turn setup failures into test panics"
)]

//! A player that does not work here is reported as that, at once, rather than
//! as a station that cannot be played. `--play` runs with a `PATH` that holds
//! only a fake mpv. No network or audio device is used.

use std::{fs, os::unix::fs::PermissionsExt as _, process::Command};

/// The error `radio-slate --play` ends with when mpv is `script`.
fn play_with(script: &str) -> String {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let mpv = bin.join("mpv");
    fs::write(
        &mpv,
        format!(
            "#!/bin/sh\necho x >> '{}'\n{script}",
            root.path().join("starts").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&mpv, fs::Permissions::from_mode(0o755)).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_radio-slate"))
            .args(args)
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path())
            .env("XDG_STATE_HOME", root.path())
            .env("PATH", &bin)
            .output()
            .unwrap()
    };
    let output = run(&["--play"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let starts = fs::read_to_string(root.path().join("starts")).unwrap();
    assert_eq!(starts.lines().count(), 1, "a broken player was tried again");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn a_crashing_player_is_an_error() {
    let error = play_with("kill -ABRT $$\n");
    assert!(error.contains("the audio player could not run"), "{error}");
}

#[test]
fn a_player_missing_a_library_says_which() {
    let error = play_with("echo 'cannot open libavcodec.so.60' >&2\nexit 127\n");
    assert!(
        error.contains("the audio player could not run: cannot open libavcodec.so.60"),
        "{error}"
    );
}

#[test]
fn a_missing_sound_device_is_not_a_station_error() {
    let error = play_with(
        "echo 'Could not open/initialize audio device -> no sound.'\n\
         echo radio-slate:playback-started\n\
         echo radio-slate:position=0.000000\n\
         exit 2\n",
    );
    assert!(error.contains("no sound device is available"), "{error}");
}
