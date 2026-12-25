//! Native commands shared by the CLI and desktop; no shell or runtime downloads.
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub(crate) fn background_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: do not flash a console for desktop subprocesses.
        // Piped stdio still works; we own and stop the process directly.
        let mut command = Command::new(program);
        command.creation_flags(0x08000000);
        command
    }
    #[cfg(not(windows))]
    Command::new(program)
}

/// Where an installed player is, looking past PATH in two cases: Finder does
/// not pass the interactive shell's PATH to apps on macOS, and winget's mpv
/// package does not add itself to PATH on Windows.
pub(crate) fn find_player(name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let fallbacks: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/opt/local/bin",
            "/Applications/mpv.app/Contents/MacOS",
        ]
    } else {
        &[]
    };
    std::env::var_os("PATH")
        .as_deref()
        .into_iter()
        .flat_map(std::env::split_paths)
        .chain(fallbacks.iter().map(PathBuf::from))
        .chain(
            std::env::var_os("ProgramFiles")
                .filter(|_| cfg!(windows))
                .map(|dir| PathBuf::from(dir).join("MPV Player")),
        )
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&file))
        .find(|candidate| Path::is_file(candidate))
}

/// Whether anything on this computer can play a stream.
#[must_use]
pub fn has_audio_player() -> bool {
    ["mpv", "ffplay"]
        .into_iter()
        .any(|name| find_player(name).is_some())
}

/// OS-provided curl on macOS and Windows; Linux keeps using PATH.
pub fn curl_command() -> std::io::Result<Command> {
    #[cfg(windows)]
    let program = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "SystemRoot is not absolute")
        })?
        .join("System32")
        .join("curl.exe");
    #[cfg(target_os = "macos")]
    let program = "/usr/bin/curl";
    #[cfg(not(any(windows, target_os = "macos")))]
    let program = "curl";
    Ok(background_command(program))
}
