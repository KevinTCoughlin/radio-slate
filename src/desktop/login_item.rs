//! Cross-platform launch-on-login integration via `auto-launch`
//! (`SMAppService::mainApp` on macOS 13+, XDG Autostart on Linux, HKCU Run on Windows).

use std::path::{Path, PathBuf};

use anyhow::Result;
use auto_launch::{AutoLaunch, AutoLaunchBuilder};

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use auto_launch::LinuxLaunchMode;
#[cfg(target_os = "macos")]
use auto_launch::MacOSLaunchMode;
#[cfg(windows)]
use auto_launch::WindowsEnableMode;

const APP_NAME: &str = "ShoutKit";

#[cfg(target_os = "macos")]
pub(crate) const LOGIN_ITEMS_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.LoginItems-Settings.extension";

/// Return the enclosing `.app` bundle when `exe` sits at the macOS bundle
/// layout `<Bundle>.app/Contents/MacOS/<exe>`.
#[cfg(target_os = "macos")]
pub(crate) fn macos_app_bundle_for_exe(exe: &Path) -> Option<&Path> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name() != Some(std::ffi::OsStr::new("MacOS")) {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name() != Some(std::ffi::OsStr::new("Contents")) {
        return None;
    }
    let bundle = contents_dir.parent()?;
    is_macos_app_bundle(bundle).then_some(bundle)
}

/// Resolve the launcher target path from the running executable.
///
/// On macOS, when running inside a `.app` bundle, return the bundle directory
/// (`.../ShoutKit GPUI.app`) rather than the nested Mach-O binary.
pub(crate) fn app_launch_path(exe: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(bundle) = macos_app_bundle_for_exe(exe) {
        return bundle.to_path_buf();
    }
    exe.to_path_buf()
}

fn is_macos_app_bundle(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some("app")
}

/// Whether the running executable lives inside a macOS `.app` bundle.
#[cfg(target_os = "macos")]
pub(crate) fn is_running_from_app_bundle() -> bool {
    std::env::current_exe().is_ok_and(|exe| macos_app_bundle_for_exe(&exe).is_some())
}

/// Inline status caption explaining OS approval requirements for launch on login.
#[cfg(target_os = "macos")]
pub(crate) fn approval_hint(enabled: bool) -> &'static str {
    if !is_running_from_app_bundle() {
        "Available when ShoutKit runs as an installed app."
    } else if enabled {
        "If ShoutKit does not open at login, allow it in System Settings > General > Login Items."
    } else {
        "Open ShoutKit when you sign in. macOS may ask you to allow it in System Settings."
    }
}

fn build_auto_launch() -> Result<(AutoLaunch, PathBuf)> {
    let exe = std::env::current_exe()?;
    let target = app_launch_path(&exe);
    let target_str = target
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("executable path is not valid UTF-8"))?;

    let mut builder = AutoLaunchBuilder::new();
    builder.set_app_name(APP_NAME).set_app_path(target_str);

    #[cfg(target_os = "macos")]
    builder.set_macos_launch_mode(MacOSLaunchMode::SMAppService);
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    builder.set_linux_launch_mode(LinuxLaunchMode::XdgAutostart);
    #[cfg(windows)]
    builder.set_windows_enable_mode(WindowsEnableMode::CurrentUser);

    let launcher = builder
        .build()
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok((launcher, target))
}

/// Read the OS login-item registration state without failing UI initialization.
pub(crate) fn is_enabled() -> bool {
    let Ok((launcher, _)) = build_auto_launch() else {
        return false;
    };
    match launcher.is_enabled() {
        Ok(enabled) => enabled,
        Err(error) => {
            tracing::debug!(%error, "could not query launch-at-login state");
            false
        }
    }
}

/// Enable or disable OS launch-at-login registration and return the resulting state.
pub(crate) fn set_enabled(enable: bool) -> Result<bool> {
    let (launcher, target) = build_auto_launch()?;
    let outcome = if enable {
        launcher.enable()
    } else {
        launcher.disable()
    };
    if let Err(error) = outcome {
        if cfg!(target_os = "macos") && !is_macos_app_bundle(&target) {
            anyhow::bail!("requires launching from an installed ShoutKit.app bundle ({error})");
        }
        return Err(error.into());
    }
    let active = launcher.is_enabled().unwrap_or(enable);
    tracing::info!(enabled = active, "updated launch-at-login registration");
    Ok(active)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_launch_path_resolves_bundle_when_nested_in_macos_app() {
        let exe = Path::new("/Applications/ShoutKit GPUI.app/Contents/MacOS/shoutkit");
        let resolved = app_launch_path(exe);
        if cfg!(target_os = "macos") {
            assert_eq!(resolved, Path::new("/Applications/ShoutKit GPUI.app"));
            assert!(is_macos_app_bundle(&resolved));
        } else {
            assert_eq!(resolved, exe);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn app_launch_path_ignores_non_bundle_dot_app_ancestors() {
        for exe in [
            "/Users/test/my.app/target/debug/shoutkit",
            "/Users/test/my.app/Contents/Helpers/shoutkit",
            "/Users/test/my.app/Contents/MacOS/nested/shoutkit",
            "/Users/test/Contents/MacOS/shoutkit",
        ] {
            let path = Path::new(exe);
            assert_eq!(app_launch_path(path), path, "{exe}");
        }
    }
}
