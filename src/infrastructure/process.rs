//! Native commands shared by the CLI and desktop; no shell or runtime downloads.
use std::process::Command;

#[cfg(windows)]
use std::{os::windows::process::CommandExt, path::PathBuf};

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
