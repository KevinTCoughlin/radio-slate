#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    reason = "integration tests use unwrap to turn setup failures into test panics"
)]

//! Volume and equalizer changes reach a running mpv without a restart, and
//! are reported as missed by players that cannot take them.
//!
//! Each test runs [`driver`] in a process of its own, whose `PATH` holds only
//! fake players: shell scripts that note each start, and for a listening mpv
//! hand over to [`fake_mpv`]. No network or audio device is used.

use std::{
    env, fs,
    io::{BufRead as _, BufReader, Write as _},
    os::unix::{fs::PermissionsExt as _, net::UnixListener},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use radio_slate::{
    application::AudioPlayback as _, core::playback::EqualizerPreset, domain::Station,
    infrastructure::HttpAudioPlayer,
};
use serde_json::{Value, json};

/// Notes the start, then becomes `fake_mpv` on the socket it was given.
const LISTENING_MPV: &str = r#"#!/bin/sh
echo "START mpv $*" >> "$SOUND_TEST_DIR/starts"
for arg; do
  case "$arg" in
    --input-ipc-server=*) export SOUND_TEST_SOCKET="${arg#*=}" ;;
  esac
done
exec "$SOUND_TEST_EXE" --ignored --exact --nocapture fake_mpv
"#;
const DEAF_MPV: &str = r#"#!/bin/sh
echo "START mpv $*" >> "$SOUND_TEST_DIR/starts"
exec /bin/sleep 60
"#;
const FFPLAY: &str = r#"#!/bin/sh
echo "START ffplay $*" >> "$SOUND_TEST_DIR/starts"
exec /bin/sleep 60
"#;

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn install(bin: &Path, name: &str, script: &str, mode: u32) {
    let path = bin.join(name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Run [`driver`] with `scenario` and the fake `players` (name, script, mode).
fn drive(scenario: &str, players: &[(&str, &str, u32)]) {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let sockets = root.path().join("run");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&sockets).unwrap();
    for (name, script, mode) in players {
        install(&bin, name, script, *mode);
    }
    let exe = env::current_exe().unwrap();
    let output = Command::new(&exe)
        .args(["--ignored", "--exact", "--nocapture", "driver"])
        .env("PATH", &bin)
        .env("XDG_RUNTIME_DIR", &sockets)
        .env("SOUND_TEST_DIR", root.path())
        .env("SOUND_TEST_EXE", &exe)
        .env("SOUND_TEST_SCENARIO", scenario)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{scenario}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let left: Vec<_> = fs::read_dir(&sockets).unwrap().collect();
    assert!(left.is_empty(), "{scenario} left {left:?}");
}

#[test]
fn a_listening_mpv_changes_without_a_restart() {
    drive("live", &[("mpv", LISTENING_MPV, 0o755)]);
}

#[test]
fn a_deaf_mpv_needs_a_restart() {
    drive("restart", &[("mpv", DEAF_MPV, 0o755)]);
}

#[test]
fn ffplay_needs_a_restart() {
    // An mpv that cannot be started hides one installed on this computer.
    drive("restart", &[("mpv", "", 0o644), ("ffplay", FFPLAY, 0o755)]);
}

#[test]
fn mpv_is_not_asked_to_listen_by_default() {
    drive("default", &[("mpv", DEAF_MPV, 0o755)]);
}

/// Like mpv: listen, confirm every command, and stay until stopped.
#[test]
#[ignore = "subprocess fixture"]
fn fake_mpv() {
    let (Some(dir), Some(socket)) = (
        env::var_os("SOUND_TEST_DIR").map(PathBuf::from),
        env::var_os("SOUND_TEST_SOCKET"),
    ) else {
        return;
    };
    let mut log = fs::File::create(dir.join("commands")).unwrap();
    for stream in UnixListener::bind(socket).unwrap().incoming() {
        let stream = stream.unwrap();
        for line in BufReader::new(&stream).lines().map_while(Result::ok) {
            let request: Value = serde_json::from_str(&line).unwrap();
            writeln!(log, "{}", request["command"]).unwrap();
            let reply = json!({"request_id": request["request_id"], "error": "success"});
            writeln!(&stream, "{reply}").unwrap();
        }
    }
}

#[test]
#[ignore = "subprocess fixture"]
fn driver() {
    let (Some(dir), Ok(scenario)) = (
        env::var_os("SOUND_TEST_DIR").map(PathBuf::from),
        env::var("SOUND_TEST_SCENARIO"),
    ) else {
        return;
    };
    // One entry per start; mpv's arguments contain line breaks.
    let starts = || -> Vec<String> {
        fs::read_to_string(dir.join("starts"))
            .unwrap_or_default()
            .split("START ")
            .skip(1)
            .map(str::to_owned)
            .collect()
    };
    let sockets = || fs::read_dir(dir.join("run")).unwrap().count();
    let station = Station::new("Local", "http://127.0.0.1:9/live.mp3", "test").unwrap();

    let player = HttpAudioPlayer::new();
    assert!(player.sound_is_current(), "nothing is running yet");
    if scenario != "default" {
        player.allow_live_sound();
    }
    player.set_volume_percent(40);
    player.play_station(&station).unwrap();
    assert!(player.sound_is_current(), "it started with this sound");
    wait_for("the player to start", || starts().len() == 1);
    assert!(starts()[0].contains("volume"), "{:?}", starts());
    assert_eq!(
        starts()[0].contains("--input-ipc-server="),
        scenario != "default" && starts()[0].starts_with("mpv"),
    );

    player.set_volume_percent(0);
    player.set_equalizer_preset(EqualizerPreset::Vocal);
    if scenario == "live" {
        wait_for("mpv to take the changes", || player.sound_is_current());
        let commands = fs::read_to_string(dir.join("commands")).unwrap();
        assert!(
            commands.contains(r#"["set_property","volume",0]"#),
            "{commands}"
        );
        assert!(commands.contains("lavfi=[equalizer="), "{commands}");
        assert!(player.is_active());
        assert_eq!(starts().len(), 1, "mpv was restarted");
        assert_eq!(sockets(), 1);
    } else {
        // As long as the desktop waits before it restarts.
        std::thread::sleep(Duration::from_millis(400));
        assert!(!player.sound_is_current());
        player.play_station(&station).unwrap();
        assert!(player.sound_is_current(), "the restart applied it");
        wait_for("the restart", || starts().len() == 2);
        assert!(starts()[1].contains("equalizer="), "{:?}", starts());
    }

    player.stop_playback().unwrap();
    assert_eq!(sockets(), 0, "stopping left a socket behind");
}
