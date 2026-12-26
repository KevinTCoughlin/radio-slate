#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::dbg_macro,
    clippy::todo,
    reason = "integration tests use unwrap to turn setup failures into test panics"
)]

//! `radio-slate --play` stops mpv when it is asked to quit by a signal.
//! A fake `mpv` on `PATH` prints the start marker and sleeps; the test reads
//! its pid from a file and checks it is gone once radio-slate has exited.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

const FAKE_MPV: &str = r#"#!/bin/sh
echo "$@" > "$FAKE_MPV_PID.args"
echo $$ > "$FAKE_MPV_PID"
echo radio-slate:playback-started
exec sleep 300
"#;

fn running(pid: u32) -> bool {
    // Gone, or a zombie waiting for its new parent to reap it.
    if !cfg!(target_os = "linux") {
        let ps = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
        return !state.is_empty() && !state.starts_with('Z');
    }
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            let state = stat.rsplit_once(')')?.1.split_whitespace().next()?;
            Some(state != "Z")
        })
        .unwrap_or(false)
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn library(config_home: &Path) {
    let dir = config_home.join("radio-slate");
    fs::create_dir_all(&dir).unwrap();
    // Port 9 (discard): the fake mpv never connects anyway.
    fs::write(
        dir.join("stations.json"),
        r#"{"version":1,"stations":[{"id":"station-local","name":"Local",
            "url":"http://127.0.0.1:9/live.mp3","genre":"test"}]}"#,
    )
    .unwrap();
}

fn play(root: &TempDir) -> (Child, u32) {
    play_with(root, Command::new(env!("CARGO_BIN_EXE_radio-slate")))
}

fn play_with(root: &TempDir, mut command: Command) -> (Child, u32) {
    let bin = root.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let mpv = bin.join("mpv");
    fs::write(&mpv, FAKE_MPV).unwrap();
    fs::set_permissions(&mpv, fs::Permissions::from_mode(0o755)).unwrap();
    let config_home = root.path().join("config");
    library(&config_home);
    let pid_file = root.path().join("mpv.pid");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

    let child = command
        .arg("--play")
        .env("PATH", path)
        .env("XDG_CONFIG_HOME", &config_home)
        .env("FAKE_MPV_PID", &pid_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for("the fake mpv to start", || {
        fs::read_to_string(&pid_file).is_ok_and(|pid| pid.ends_with('\n'))
    });
    let mpv_pid = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(running(mpv_pid));
    (child, mpv_pid)
}

fn kill(pid: u32, signal: &str) {
    let status = Command::new("kill")
        .args([format!("-{signal}"), pid.to_string()])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn a_quit_signal_stops_mpv_before_radio_slate_exits() {
    for (signal, code) in [("TERM", 143), ("INT", 130), ("HUP", 129)] {
        let root = TempDir::new().unwrap();
        let (mut child, mpv_pid) = play(&root);

        // Only radio-slate gets it, as from `kill`, `pkill` or a service
        // manager; its default action would leave mpv playing.
        kill(child.id(), signal);

        let mut status = None;
        wait_for("radio-slate to exit", || {
            status = child.try_wait().unwrap();
            status.is_some()
        });
        let left = running(mpv_pid);
        if left {
            kill(mpv_pid, "KILL");
        }
        assert!(!left, "SIG{signal} left mpv {mpv_pid} running");
        assert_eq!(status.unwrap().code(), Some(code), "SIG{signal}");
    }
}

#[test]
fn play_uses_the_saved_volume_and_equalizer() {
    let root = TempDir::new().unwrap();
    let dir = root.path().join("config/radio-slate");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("config.json"),
        r#"{"volume_percent":35,"equalizer_preset":"bass_boost"}"#,
    )
    .unwrap();

    let (mut child, _) = play(&root);
    kill(child.id(), "TERM");
    child.wait().unwrap();

    let args = fs::read_to_string(root.path().join("mpv.pid.args")).unwrap();
    assert!(args.contains("--volume=35"), "{args}");
    assert!(args.contains("--af="), "{args}");
}

#[cfg(target_os = "linux")]
#[test]
fn nohup_keeps_playing_after_a_hang_up() {
    let root = TempDir::new().unwrap();
    let mut nohup = Command::new("nohup");
    nohup.arg(env!("CARGO_BIN_EXE_radio-slate"));
    let (mut child, mpv_pid) = play_with(&root, nohup);

    kill(child.id(), "HUP");
    // Longer than --play takes to act on a signal.
    std::thread::sleep(Duration::from_millis(800));
    let exited = child.try_wait().unwrap();
    let playing = running(mpv_pid);

    kill(child.id(), "TERM");
    assert_eq!(child.wait().unwrap().code(), Some(143));
    assert!(exited.is_none(), "the hang-up ended radio-slate");
    assert!(playing, "the hang-up stopped mpv");
}

#[test]
fn a_reader_that_went_away_stops_playback_quietly() {
    let root = TempDir::new().unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let bin = root.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let mpv = bin.join("mpv");
    fs::write(&mpv, FAKE_MPV).unwrap();
    fs::set_permissions(&mpv, fs::Permissions::from_mode(0o755)).unwrap();
    library(&root.path().join("config"));

    let output = Command::new(env!("CARGO_BIN_EXE_radio-slate"))
        .arg("--play")
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("FAKE_MPV_PID", root.path().join("mpv.pid"))
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    // mpv may have been stopped before it wrote its pid.
    if let Ok(pid) = fs::read_to_string(root.path().join("mpv.pid"))
        && let Ok(pid) = pid.trim().parse()
    {
        assert!(!running(pid), "mpv {pid} was left running");
    }
}
