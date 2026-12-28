//! Native commands shared by the CLI and desktop; no shell or runtime downloads.
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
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
        .find(|candidate| is_executable_file(candidate))
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Whether anything on this computer can play a stream.
#[must_use]
pub fn has_audio_player() -> bool {
    ["mpv", "ffplay"]
        .into_iter()
        .any(|name| find_player(name).is_some())
}

/// OS-provided curl on macOS and Windows; Linux keeps using PATH.
fn curl_command() -> std::io::Result<Command> {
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

/// Redirects followed. Browsers allow far more than these requests need.
const MAX_REDIRECTS: &str = "5";

/// One request made with `curl`, and what it is allowed to do. Every request
/// in the app is built here, so the safety flags cannot differ by accident.
/// Callers add what they need on top, such as `--fail` or a size limit.
#[derive(Debug, Clone, Copy)]
pub struct CurlRequest<'a> {
    pub url: &'a str,
    /// Allow plain `http`, for the first URL and for redirects.
    pub allow_http: bool,
    pub follow_redirects: bool,
    /// Bounds the whole transfer, not only the connection.
    pub timeout: Duration,
    pub user_agent: &'a str,
}

impl CurlRequest<'_> {
    /// The request as a command for the system's `curl`.
    pub fn command(&self) -> std::io::Result<Command> {
        curl_command().map(|command| self.add_to(command))
    }

    /// The request as a command for `program` instead of the system's `curl`.
    pub(crate) fn command_for(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        self.add_to(background_command(program))
    }

    fn add_to(&self, mut command: Command) -> Command {
        let schemes = if self.allow_http {
            "=https,http"
        } else {
            "=https"
        };
        // `--disable` only works as the first argument: it keeps a user's
        // ~/.curlrc out of the request.
        command.args(["--disable", "--silent", "--globoff", "--proto", schemes]);
        if self.follow_redirects {
            command.args([
                "--location",
                "--max-redirs",
                MAX_REDIRECTS,
                "--proto-redir",
                schemes,
            ]);
        }
        command
            .arg("--max-time")
            .arg(format!("{:.3}", self.timeout.as_secs_f64().max(0.001)))
            .args(["--user-agent", self.user_agent])
            // Not positional, so a URL can never be read as an option.
            .args(["--url", self.url]);
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(request: &CurlRequest<'_>) -> Vec<String> {
        request
            .command_for("curl")
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn curl_ignores_the_user_config_and_stays_on_the_allowed_schemes() {
        let request = CurlRequest {
            url: "--output=/tmp/x",
            allow_http: false,
            follow_redirects: true,
            timeout: Duration::from_millis(1500),
            user_agent: "test/1",
        };
        let https = args(&request);
        let has = |args: &[String], pair: [&str; 2]| args.windows(2).any(|w| w == pair);
        assert_eq!(https[0], "--disable", "curl only honours it first");
        assert!(has(&https, ["--proto", "=https"]), "{https:?}");
        assert!(has(&https, ["--proto-redir", "=https"]), "{https:?}");
        assert!(has(&https, ["--max-time", "1.500"]), "{https:?}");
        assert!(has(&https, ["--url", "--output=/tmp/x"]), "{https:?}");

        let http = args(&CurlRequest {
            allow_http: true,
            follow_redirects: false,
            ..request
        });
        assert!(has(&http, ["--proto", "=https,http"]), "{http:?}");
        assert!(!http.iter().any(|arg| arg == "--location"), "{http:?}");
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "subprocess fixture for find_player_skips_non_executable_files"]
    fn find_player_fixture() {
        if std::env::var_os("RADIO_SLATE_TEST_FIND_PLAYER").as_deref() != Some("1".as_ref()) {
            return;
        }
        let expected = PathBuf::from(
            std::env::var_os("RADIO_SLATE_TEST_EXPECTED_MPV")
                .expect("RADIO_SLATE_TEST_EXPECTED_MPV must be set"),
        );
        assert_eq!(
            find_player("mpv").as_deref(),
            Some(expected.as_path()),
            "find_player should skip non-executable mpv and resolve the later executable"
        );
        assert_eq!(
            find_player("shoutkit-nonexec-probe"),
            None,
            "find_player must ignore a non-executable regular file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn find_player_skips_non_executable_files() {
        use std::{fs, os::unix::fs::PermissionsExt};
        use tempfile::TempDir;

        let root = TempDir::new().unwrap();
        let nonexec_dir = root.path().join("nonexec");
        let exec_dir = root.path().join("exec");
        fs::create_dir_all(&nonexec_dir).unwrap();
        fs::create_dir_all(&exec_dir).unwrap();

        let nonexec_mpv = nonexec_dir.join("mpv");
        fs::write(&nonexec_mpv, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&nonexec_mpv, fs::Permissions::from_mode(0o644)).unwrap();

        let nonexec_probe = nonexec_dir.join("shoutkit-nonexec-probe");
        fs::write(&nonexec_probe, "not executable").unwrap();
        fs::set_permissions(&nonexec_probe, fs::Permissions::from_mode(0o644)).unwrap();

        let exec_mpv = exec_dir.join("mpv");
        fs::write(&exec_mpv, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&exec_mpv, fs::Permissions::from_mode(0o755)).unwrap();

        let path = std::env::join_paths([nonexec_dir.as_path(), exec_dir.as_path()]).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--nocapture",
                "--exact",
                "infrastructure::process::tests::find_player_fixture",
            ])
            .env("RADIO_SLATE_TEST_FIND_PLAYER", "1")
            .env("RADIO_SLATE_TEST_EXPECTED_MPV", &exec_mpv)
            .env("PATH", &path)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "find_player fixture failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
