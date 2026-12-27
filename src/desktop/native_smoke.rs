//! Opt-in native test harness; not part of the shipped executable.
//! Open and draw the real GPUI window, tune a fake mpv, then close the window.
#[cfg(any(target_os = "macos", windows))]
#[allow(
    dead_code,
    unused_imports,
    reason = "harness = false compiles #[cfg(test)] modules without a test runner"
)]
#[path = "main.rs"]
mod app;

#[cfg(any(target_os = "macos", windows))]
fn main() -> anyhow::Result<()> {
    use std::{
        cell::Cell,
        env, fs,
        io::Write as _,
        path::PathBuf,
        rc::Rc,
        time::{Duration, Instant},
    };

    use anyhow::{Context as _, ensure};

    let Some(lock) = env::var_os("SHOUTKIT_SMOKE_LOCK").map(PathBuf::from) else {
        if env::var_os("SHOUTKIT_NATIVE_SMOKE").is_some() {
            return run_smoke();
        }
        return Ok(());
    };

    if env::args_os().nth(1).as_deref() == Some("--no-video".as_ref()) {
        // Actual child launched by HttpAudioPlayer, deliberately without
        // network, decoding, a shell, or audio hardware.
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(lock)?;
        file.lock()?;
        println!("radio-slate:playback-started");
        std::io::stdout().flush()?;
        std::thread::sleep(Duration::from_secs(30));
        drop(file);
        anyhow::bail!("fixture was not stopped by the desktop");
    }

    ensure!(env::args_os().nth(1).as_deref() == Some("--window".as_ref()));
    let path = lock.with_file_name("stations.json");
    // A named audio extension bypasses curl's playlist sniff. The fake player
    // never reads the URL; use an IANA-reserved name as an additional guard.
    let station = radio_slate::domain::Station::new(
        "Offline fixture",
        "https://example.invalid/play.mp3",
        "Test",
    )
    .map_err(anyhow::Error::msg)?;
    let exercised = Rc::new(Cell::new(false));
    let has_fonts = Rc::new(Cell::new(false));
    let update_flow_ok = Rc::new(Cell::new(false));
    let reached_playing = exercised.clone();
    let fonts_loaded = has_fonts.clone();
    let verified_updates = update_flow_ok.clone();
    let verified_marker = lock.with_file_name("smoke-verified.ok");
    app::window::run_with_close_policy(
        path,
        vec![],
        vec![station],
        true,
        move |desktop, window, cx| {
            fonts_loaded.set(!cx.text_system().all_font_names().is_empty());
            let desktop = desktop.downgrade();
            window.on_next_frame(move |window, cx| {
                let handle = window.window_handle();
                // Dated in the future, or a nightly build would be newer than it.
                let releases_fixture = r#"[
                    {
                        "tag_name": "nightly",
                        "name": "Nightly (20991225 · e447f3a)",
                        "html_url": "https://github.com/KevinTCoughlin/radio-slate/releases/tag/nightly",
                        "prerelease": true,
                        "published_at": "2099-12-23T06:42:17Z",
                        "updated_at": "2099-12-25T06:48:49Z",
                        "assets": [
                            {
                                "name": "shoutkit-v0.2.0-nightly.20991225.e447f3a-macos-arm64.zip",
                                "browser_download_url": "https://github.com/KevinTCoughlin/radio-slate/releases/download/nightly/shoutkit-v0.2.0-nightly.20991225.e447f3a-macos-arm64.zip",
                                "size": 14500000,
                                "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                            },
                            {
                                "name": "shoutkit-v0.2.0-nightly.20991225.e447f3a-windows-arm64.zip",
                                "browser_download_url": "https://github.com/KevinTCoughlin/radio-slate/releases/download/nightly/shoutkit-v0.2.0-nightly.20991225.e447f3a-windows-arm64.zip",
                                "size": 12000000,
                                "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                            }
                        ]
                    },
                    {
                        "tag_name": "v0.2.0",
                        "name": "ShoutKit 0.2.0",
                        "html_url": "https://github.com/KevinTCoughlin/radio-slate/releases/tag/v0.2.0",
                        "prerelease": false,
                        "published_at": "2026-12-22T12:00:00Z"
                    }
                ]"#;
                if desktop
                    .update(cx, |this, cx| {
                        this.switch(crate::app::Tab::NowPlaying, window, cx);
                        this.set_rail_scope(crate::app::RailScope::Saved, cx);
                        this.set_rail_scope(crate::app::RailScope::Picks, cx);
                        this.switch(crate::app::Tab::Discover, window, cx);
                        this.switch(crate::app::Tab::Library, window, cx);
                        this.switch(crate::app::Tab::Recent, window, cx);
                        this.open_settings(
                            crate::app::settings::SettingsView::Appearance,
                            window,
                            cx,
                        );
                        this.open_settings(
                            crate::app::settings::SettingsView::Diagnostics,
                            window,
                            cx,
                        );
                        this.open_settings(crate::app::settings::SettingsView::About, window, cx);
                        this.evaluate_update_payload(releases_fixture.to_owned(), cx);
                        // Recent starts empty; tune the fixture from the Picks rail.
                        this.activate_rail_row(0, cx);
                    })
                    .is_err()
                {
                    return;
                }
                let verified_marker = verified_marker.clone();
                cx.spawn(async move |cx| {
                    use radio_slate::infrastructure::UpdateCheckState;

                    let deadline = Instant::now() + Duration::from_secs(8);
                    let mut saw_stable_up_to_date = false;
                    let mut toggled_nightly = false;
                    while Instant::now() < deadline {
                        cx.background_executor()
                            .timer(Duration::from_millis(50))
                            .await;
                        let _ = desktop.update(cx, |this, cx| {
                            if this.playing() {
                                reached_playing.set(true);
                            }
                            if !saw_stable_up_to_date
                                && !this.include_prereleases()
                                && matches!(this.update_state(), UpdateCheckState::UpToDate { .. })
                            {
                                saw_stable_up_to_date = true;
                                this.toggle_include_prereleases(cx);
                                if this.include_prereleases()
                                    && matches!(this.update_state(), UpdateCheckState::Idle)
                                {
                                    toggled_nightly = true;
                                    this.evaluate_update_payload(releases_fixture.to_owned(), cx);
                                }
                            } else if toggled_nightly
                                && let UpdateCheckState::UpdateAvailable { latest, .. } =
                                    this.update_state()
                                && latest.tag_name == "nightly"
                                && latest.nightly
                                && latest.prerelease
                                && (!cfg!(target_arch = "aarch64") || latest.asset.is_some())
                            {
                                verified_updates.set(true);
                            }
                        });
                        if reached_playing.get() && verified_updates.get() {
                            // Let GPUI draw at least one frame with the nightly update card visible.
                            cx.background_executor()
                                .timer(Duration::from_millis(100))
                                .await;
                            break;
                        }
                    }
                    // On macOS, `cx.quit()` invokes `[NSApp terminate:nil]` and
                    // terminates the process before `app.run(...)` returns.
                    // Record verification before closing so the supervisor
                    // process enforces every invariant on both macOS and Windows.
                    if fonts_loaded.get() && verified_updates.get() && reached_playing.get() {
                        let _ = fs::write(&verified_marker, "ok\n");
                    } else {
                        eprintln!(
                            "native smoke failed before window close: fonts={} updates={} playing={}",
                            fonts_loaded.get(),
                            verified_updates.get(),
                            reached_playing.get(),
                        );
                        let _ = desktop.update(cx, |this, _| this.shutdown());
                        std::process::exit(1);
                    }
                    // Exercise the real app's window-drop and quit flow. Do not
                    // stop playback explicitly here; the owning desktop must.
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                })
                .detach();
            });
        },
    );
    ensure!(
        has_fonts.get(),
        "the native text system reported no fonts (missing font-kit feature?)"
    );
    ensure!(
        update_flow_ok.get(),
        "Settings About update flow did not transition from stable UpToDate to opted-in Nightly UpdateAvailable"
    );
    ensure!(exercised.get(), "the native window never reached playback");
    // The fake held this OS lock while playing. Reacquiring it without blocking
    // proves that it is no longer running, on both macOS and Windows.
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)?
        .try_lock()
        .context("the playback subprocess survived window close")?;
    println!(
        "Native GPUI window, Settings nightly update flow, and offline playback cleanup passed"
    );
    Ok(())
}

#[cfg(any(target_os = "macos", windows))]
fn run_smoke() -> anyhow::Result<()> {
    use std::{
        env, fs,
        process::Command,
        time::{Duration, Instant},
    };

    use anyhow::Context as _;

    let scratch = tempfile::tempdir()?;
    let test = env::current_exe()?;
    let player = scratch
        .path()
        .join(format!("mpv{}", env::consts::EXE_SUFFIX));
    fs::copy(&test, player)?;
    let path = env::join_paths(
        std::iter::once(scratch.path().to_owned())
            .chain(env::var_os("PATH").iter().flat_map(env::split_paths)),
    )?;
    let config_home = scratch.path().join("config");
    let state_home = scratch.path().join("state");
    let lock_path = scratch.path().join("playing.lock");
    let verified_marker = scratch.path().join("smoke-verified.ok");
    let mut window = Command::new(test)
        .arg("--window")
        .env("PATH", path)
        .env("XDG_CONFIG_HOME", &config_home)
        .env("XDG_STATE_HOME", &state_home)
        .env("SHOUTKIT_SMOKE_LOCK", &lock_path)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = window.try_wait()? {
            anyhow::ensure!(status.success(), "desktop smoke exited with {status}");
            anyhow::ensure!(
                verified_marker.is_file(),
                "native window exited without confirming fonts, updates, and playback"
            );
            anyhow::ensure!(
                lock_path.is_file(),
                "fake mpv never launched to acquire playing.lock"
            );
            // Reacquiring the lock without blocking proves the child exited on
            // both macOS (where cx.quit terminates early) and Windows.
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_path)?
                .try_lock()
                .context("the playback subprocess survived window close")?;
            let saved_config =
                fs::read_to_string(config_home.join("radio-slate").join("config.json"))
                    .context("expected Settings toggle to persist config.json")?;
            anyhow::ensure!(
                saved_config.contains("\"include_prereleases\": true"),
                "expected persisted config.json to have include_prereleases: true, got:\n{saved_config}"
            );
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = window.kill();
            let _ = window.wait();
            anyhow::bail!("timed out waiting for native GPUI window and cleanup");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn main() {
    // Linux has its own Xvfb smoke test.
}
