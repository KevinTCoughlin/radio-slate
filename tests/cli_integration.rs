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
