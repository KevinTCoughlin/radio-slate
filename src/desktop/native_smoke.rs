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
    let reached_playing = exercised.clone();
    let fonts_loaded = has_fonts.clone();
    app::run_with_close_policy(
        path,
        vec![],
        vec![station],
        true,
        move |desktop, window, cx| {
            fonts_loaded.set(!cx.text_system().all_font_names().is_empty());
            let desktop = desktop.downgrade();
            window.on_next_frame(move |window, cx| {
                let handle = window.window_handle();
                if desktop
                    .update(cx, |this, cx| {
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
                        this.tune(0, cx);
                    })
                    .is_err()
                {
                    return;
                }
                cx.spawn(async move |cx| {
                    let deadline = Instant::now() + Duration::from_secs(8);
                    while Instant::now() < deadline {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        if desktop
                            .update(cx, |this, _| this.playing())
                            .unwrap_or(false)
                        {
                            reached_playing.set(true);
                            break;
                        }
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
    ensure!(exercised.get(), "the native window never reached playback");
    // The fake held this OS lock while playing. Reacquiring it without blocking
    // proves that it is no longer running, on both macOS and Windows.
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)?
        .try_lock()
        .context("the playback subprocess survived window close")?;
    println!("Native GPUI window and offline playback cleanup passed");
    Ok(())
}

#[cfg(any(target_os = "macos", windows))]
fn run_smoke() -> anyhow::Result<()> {
    use std::{
        env, fs,
        process::Command,
        time::{Duration, Instant},
    };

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
    let mut window = Command::new(test)
        .arg("--window")
        .env("PATH", path)
        .env("SHOUTKIT_SMOKE_LOCK", scratch.path().join("playing.lock"))
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = window.try_wait()? {
            anyhow::ensure!(status.success(), "desktop smoke exited with {status}");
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
