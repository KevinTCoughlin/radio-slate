#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::dbg_macro,
    clippy::todo,
    reason = "integration tests use unwrap to turn setup failures into test panics"
)]

use std::process::Command;

use tempfile::TempDir;

fn run_cli(args: &[&str]) -> std::process::Output {
    let config_home = TempDir::new().unwrap();
    Command::new(env!("CARGO_BIN_EXE_radio-slate"))
        .args(args)
        .env("XDG_CONFIG_HOME", config_home.path())
        .output()
        .unwrap()
}

#[test]
fn json_list_output_is_one_valid_document() {
    let output = run_cli(&["--list", "--format", "json"]);

    assert!(output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["ready"], true);
    assert_eq!(payload["list_requested"], true);
    assert_eq!(payload["stations"].as_array().unwrap().len(), 1);
}

#[cfg(not(target_os = "linux"))]
#[test]
fn tray_mode_is_reported_as_linux_only() {
    let output = run_cli(&["--tray"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("tray mode is only available on Linux")
    );
}

#[test]
fn json_status_reports_the_service_state() {
    let output = run_cli(&["--status", "--format", "json"]);

    assert!(output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["playback_state"], "stopped");
    assert_eq!(payload["status"], "stopped");
}

#[test]
fn add_station_names_station_from_url_without_query_or_trailing_slash() {
    let config_home = TempDir::new().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_radio-slate"))
            .args(args)
            .env("XDG_CONFIG_HOME", config_home.path())
            .output()
            .unwrap()
    };

    assert!(
        run(&["--add-station", "http://h.test/live?sid=1"])
            .status
            .success()
    );
    assert!(
        run(&["--add-station", "http://ice.example.test:8000/"])
            .status
            .success()
    );
    let output = run(&["--list", "--format", "json"]);
    assert!(output.status.success());

    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let names: Vec<&str> = payload["stations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"live"), "{names:?}");
    assert!(names.contains(&"ice.example.test"), "{names:?}");
}

#[test]
fn empty_or_relative_xdg_config_home_falls_back_to_platform_config() {
    // The XDG Base Directory spec says an empty or relative
    // $XDG_CONFIG_HOME must be ignored; it must not put the library
    // under the current directory.
    for xdg in ["", "relative-config"] {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_radio-slate"))
            .args(["--add-station", "http://a.test/x"])
            .env("HOME", home.path())
            .env("APPDATA", home.path())
            .env("XDG_CONFIG_HOME", xdg)
            .current_dir(cwd.path())
            .output()
            .unwrap();

        assert!(output.status.success(), "XDG_CONFIG_HOME={xdg:?}");
        let relative = if cfg!(windows) {
            "radio-slate/stations.json"
        } else if cfg!(target_os = "macos") {
            "Library/Application Support/radio-slate/stations.json"
        } else {
            ".config/radio-slate/stations.json"
        };
        assert!(
            home.path().join(relative).exists(),
            "XDG_CONFIG_HOME={xdg:?}"
        );
        assert_eq!(
            std::fs::read_dir(cwd.path()).unwrap().count(),
            0,
            "XDG_CONFIG_HOME={xdg:?}: library written to the current directory"
        );
    }
}

#[test]
fn json_output_stays_one_document_after_add_import_and_export() {
    // --add-station, --import and --export used to print their text
    // confirmations on stdout ahead of the JSON payload, so `--format json`
    // output could not be parsed.
    let config_home = TempDir::new().unwrap();
    let playlist = config_home.path().join("in.m3u");
    std::fs::write(&playlist, "http://b.test/two.mp3\n").unwrap();
    let exported = config_home.path().join("out.json");

    let output = Command::new(env!("CARGO_BIN_EXE_radio-slate"))
        .args(["--add-station", "http://a.test/one.mp3", "--import"])
        .arg(&playlist)
        .arg("--export")
        .arg(&exported)
        .args(["--format", "json"])
        .env("XDG_CONFIG_HOME", config_home.path())
        .output()
        .unwrap();

    assert!(output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stdout)));
    assert_eq!(payload["stations_available"], 3);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("added station"), "{stderr}");
    assert!(stderr.contains("imported 1 of 1"), "{stderr}");
    assert!(stderr.contains("exported 3 stations"), "{stderr}");
    assert!(exported.exists());
}

#[test]
fn library_with_a_bad_station_still_opens_and_keeps_it() {
    // A station saved before a newer URL check used to make every command
    // fail with "failed to open station library".
    let config_home = TempDir::new().unwrap();
    let library = config_home.path().join("radio-slate/stations.json");
    std::fs::create_dir_all(library.parent().unwrap()).unwrap();
    let bad = r#"{"id":"station-old","name":"Old","url":"http:// /live","genre":"g"}"#;
    std::fs::write(
        &library,
        format!(
            r#"{{"version":1,"stations":[{{"id":"station-ok","name":"Ok","url":"http://ok.test/x","genre":"g"}},{bad}]}}"#
        ),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_radio-slate"))
            .args(args)
            .env("XDG_CONFIG_HOME", config_home.path())
            .output()
            .unwrap()
    };

    let output = run(&["--list", "--format", "json"]);
    assert!(output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let stations = payload["stations"].as_array().unwrap();
    assert_eq!(stations.len(), 1);
    assert_eq!(stations[0]["name"], "Ok");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("warning: skipped 1 station entry"),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            r#"station 2 "Old" (id "station-old"): station url host must not contain whitespace"#
        ),
        "{stderr}"
    );

    // A command that saves keeps the skipped entry for the user to fix.
    assert!(
        run(&["--add-station", "http://new.test/x"])
            .status
            .success()
    );
    let saved = std::fs::read_to_string(&library).unwrap();
    assert!(saved.contains(bad), "{saved}");
}

#[test]
fn import_adds_good_entries_and_reports_bad_ones() {
    let config_home = TempDir::new().unwrap();
    let playlist = config_home.path().join("in.json");
    std::fs::write(
        &playlist,
        r#"[{"id":"station-a","name":"A","url":"http://a.test/x","genre":"g"},
            {"id":"station-b","name":"B","url":"file:///etc/passwd","genre":"g"}]"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_radio-slate"))
        .arg("--import")
        .arg(&playlist)
        .args(["--list", "--format", "json"])
        .env("XDG_CONFIG_HOME", config_home.path())
        .output()
        .unwrap();

    assert!(output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    // The seeded KEXP plus A.
    assert_eq!(payload["stations_available"], 2);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("imported 1 of 1"), "{stderr}");
    assert!(
        stderr.contains("warning: skipped 1 invalid entry in"),
        "{stderr}"
    );
    assert!(
        stderr.contains(r#"station 2 "B" (id "station-b"): station url must use http or https"#),
        "{stderr}"
    );
}

#[test]
fn add_station_saves_the_playlist_link_as_typed_without_fetching_it() {
    // Port 9 (discard) is never asked: adding reads nothing, so a
    // playlist's tokenised entry can never become the saved station.
    let config_home = TempDir::new().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_radio-slate"))
            .args(args)
            .env("XDG_CONFIG_HOME", config_home.path())
            .output()
            .unwrap()
    };
    let link = "https://127.0.0.1:9/listen.pls?sid=1";
    let added = run(&["--add-station", link, "--name", "Linked"]);
    assert!(added.status.success(), "{added:?}");

    // As after a restart: a new process reads the library back.
    let listed = run(&["--list", "--format", "json"]);
    let payload: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let urls: Vec<&str> = payload["stations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|station| station["url"].as_str())
        .collect();
    assert!(urls.contains(&link), "{urls:?}");
}

#[test]
fn version_names_the_program_and_its_version() {
    let output = run_cli(&["--version"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        concat!("radio-slate ", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_is_an_error_without_a_panic() {
    let config_home = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_radio-slate"))
        .arg("--list")
        .env("XDG_CONFIG_HOME", config_home.path())
        .stdout(std::fs::File::create("/dev/full").unwrap())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.starts_with("failed to write output:"), "{stderr}");
}
