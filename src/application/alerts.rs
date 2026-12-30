//! Typed user-facing alerts with decoupled recovery suggestions and actions.

use std::sync::OnceLock;

use crate::domain::{PlaybackError, sanitize_diagnostic_text};

/// Visual severity of a [`DisplayableAlert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertSeverity {
    Error,
    Warning,
    Info,
}

/// Which part of the listening history a clear request covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryScope {
    RecentStations,
    HeardTracks,
    All,
}

/// Action buttons associated with a [`DisplayableAlert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertAction {
    Retry,
    CopyDetails,
    CopyInstallCommand,
    OpenPlayerDownload,
    OpenLoginItemsSettings,
    RevealDataFolder,
    ExportDiagnostics,
    ConfirmClearHistory,
    Dismiss,
}

impl AlertAction {
    /// Human-readable button label for this action.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Retry => "Retry",
            Self::CopyDetails => "Copy Details",
            Self::CopyInstallCommand => "Copy Install Command",
            Self::OpenPlayerDownload => "Get mpv",
            Self::OpenLoginItemsSettings => "Open Login Items Settings",
            Self::RevealDataFolder => "Reveal Data Folder",
            Self::ExportDiagnostics => "Export Diagnostics",
            Self::ConfirmClearHistory => "Clear History",
            Self::Dismiss => "Dismiss",
        }
    }

    /// Whether this action permanently removes user data.
    #[must_use]
    pub fn is_destructive(self) -> bool {
        matches!(self, Self::ConfirmClearHistory)
    }
}

/// Where to get mpv without a package manager.
pub const PLAYER_DOWNLOAD_URL: &str = "https://mpv.io/installation/";

/// The command that installs the `mpv` audio backend here, when it is known.
#[must_use]
pub fn audio_backend_install_command() -> Option<&'static str> {
    static CACHED: OnceLock<Option<&'static str>> = OnceLock::new();
    *CACHED.get_or_init(|| {
        if cfg!(target_os = "macos") {
            Some("brew install mpv")
        } else if cfg!(windows) {
            Some("winget install --id=shinchiro.mpv -e")
        } else if std::path::Path::new("/run/ostree-booted").exists() {
            // Silverblue, Bazzite and the like: the system is read-only to dnf.
            None
        } else {
            let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
            linux_install_command(&os_release)
        }
    })
}

/// Pick the package manager from the `ID` and `ID_LIKE` of an os-release file.
fn linux_install_command(os_release: &str) -> Option<&'static str> {
    let field = |key: &str| {
        os_release
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .map_or_default(|value| value.trim_matches(['"', '\'']).to_ascii_lowercase())
    };
    let (id, like) = (field("ID"), field("ID_LIKE"));
    // SteamOS is Arch with a read-only system, where pacman does not stick.
    if id == "steamos" {
        return None;
    }
    std::iter::once(id.as_str())
        .chain(like.split_whitespace())
        .find_map(|name| match name {
            "fedora" | "rhel" => Some("sudo dnf install mpv"),
            "debian" | "ubuntu" => Some("sudo apt install mpv"),
            "arch" => Some("sudo pacman -S mpv"),
            "suse" | "opensuse" => Some("sudo zypper install mpv"),
            _ => None,
        })
}

/// Typed hint for why stream playback failed, avoiding false matches on station names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlaybackFailureHint {
    #[default]
    Generic,
    AuthRejected,
    StreamNotFound,
    TimedOut,
}

/// Typed alerts presented by the application layer with decoupled title,
/// message, recovery guidance, severity, copyable details, and actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayableAlert {
    MissingAudioBackend {
        details: Option<String>,
    },
    /// mpv or ffplay is installed, but it does not run.
    BrokenAudioBackend {
        details: String,
    },
    NoSoundDevice,
    PlaybackFailed {
        station_name: String,
        details: String,
        hint: PlaybackFailureHint,
    },
    DirectoryUnavailable {
        details: String,
    },
    LoginItemNeedsApproval {
        details: Option<String>,
    },
    StorageFailed {
        operation: String,
        details: String,
    },
    /// Something other than saving ShoutKit's own data went wrong.
    OperationFailed {
        operation: String,
        suggestion: String,
        details: String,
    },
    ConfirmClearHistory {
        scope: HistoryScope,
        recent_count: usize,
        heard_count: usize,
    },
    Notice {
        title: String,
        message: String,
    },
}

fn count_label(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

impl DisplayableAlert {
    /// Short heading for the alert.
    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::MissingAudioBackend { .. } => "ShoutKit Needs mpv to Play Audio".to_owned(),
            Self::BrokenAudioBackend { .. } => "The Audio Player Could Not Run".to_owned(),
            Self::NoSoundDevice => "No Sound Device".to_owned(),
            Self::PlaybackFailed { .. } => "Playback Failed".to_owned(),
            Self::DirectoryUnavailable { .. } => "Station Directory Unavailable".to_owned(),
            Self::LoginItemNeedsApproval { .. } => "Login Item Needs Approval".to_owned(),
            Self::StorageFailed { .. } => "Could Not Save Data".to_owned(),
            Self::OperationFailed { operation, .. } => format!("Could Not {operation}"),
            Self::ConfirmClearHistory { scope, .. } => match scope {
                HistoryScope::RecentStations => "Clear recent stations?",
                HistoryScope::HeardTracks => "Clear heard tracks?",
                HistoryScope::All => "Clear all listening history?",
            }
            .to_owned(),
            Self::Notice { title, .. } => title.clone(),
        }
    }

    /// Concise explanation of what happened.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::MissingAudioBackend { .. } => {
                "mpv is a free player that ShoutKit uses for sound. It isn't installed yet."
                    .to_owned()
            }
            Self::BrokenAudioBackend { .. } => {
                "mpv is installed, but it stopped before it could play anything. The station is not the problem."
                    .to_owned()
            }
            Self::NoSoundDevice => {
                "mpv found nothing to play sound on. The station is not the problem.".to_owned()
            }
            Self::PlaybackFailed { station_name, .. } => {
                format!("Could not play \"{station_name}\".")
            }
            Self::DirectoryUnavailable { .. } => {
                "The station directory could not be reached right now.".to_owned()
            }
            Self::LoginItemNeedsApproval { .. } => {
                "macOS needs your approval before ShoutKit can open at login.".to_owned()
            }
            Self::StorageFailed { operation, .. } => {
                format!("ShoutKit could not {operation}.")
            }
            Self::OperationFailed { suggestion, .. } => suggestion.clone(),
            Self::ConfirmClearHistory {
                scope,
                recent_count,
                heard_count,
            } => {
                let stations = count_label(*recent_count, "recent station");
                let tracks = count_label(*heard_count, "heard track");
                let removed = match scope {
                    HistoryScope::RecentStations => stations,
                    HistoryScope::HeardTracks => tracks,
                    HistoryScope::All => format!("{stations} and {tracks}"),
                };
                format!("This removes {removed} from this device. It can't be undone.")
            }
            Self::Notice { message, .. } => message.clone(),
        }
    }

    /// Actionable next-step guidance decoupled from the primary error message.
    #[must_use]
    pub fn recovery_suggestion(&self) -> Option<String> {
        match self {
            Self::MissingAudioBackend { .. } => {
                let install = audio_backend_install_command().map_or_else(
                    || "Install mpv with your software center or package manager".to_owned(),
                    |command| format!("Run “{command}” in a terminal, or download mpv"),
                );
                // A running Windows app does not see a changed PATH.
                Some(if cfg!(windows) {
                    format!(
                        "{install} and add its folder to PATH. Then quit and reopen ShoutKit."
                    )
                } else {
                    format!("{install}. Then press Retry.")
                })
            }
            Self::BrokenAudioBackend { .. } => Some(
                "Update or reinstall mpv, then press Retry. To see what is wrong, run “mpv --version” in a terminal."
                    .to_owned(),
            ),
            Self::NoSoundDevice => Some(
                "Connect speakers or headphones, or choose an output in your system's sound settings. Then press Retry. If your mpv.conf names a device, check that it is connected."
                    .to_owned(),
            ),
            Self::PlaybackFailed { hint, .. } => match hint {
                PlaybackFailureHint::AuthRejected => Some(
                    "The stream rejected the connection. The station may need a subscription. Try another one."
                        .to_owned(),
                ),
                PlaybackFailureHint::StreamNotFound => Some(
                    "This station's stream may have moved. Search for the station again, or try another one."
                        .to_owned(),
                ),
                PlaybackFailureHint::TimedOut => Some(
                    "Check your internet connection and retry, or try another station.".to_owned(),
                ),
                PlaybackFailureHint::Generic => Some(
                    "Retry playback, try another station, or export diagnostics if the problem persists."
                        .to_owned(),
                ),
            },
            Self::DirectoryUnavailable { .. } => Some(
                "Check your internet connection and try again. Your saved library remains available offline."
                    .to_owned(),
            ),
            Self::LoginItemNeedsApproval { .. } => Some(
                "Open System Settings > General > Login Items and allow ShoutKit."
                    .to_owned(),
            ),
            Self::StorageFailed { .. } => Some(
                "Check that the data folder is writable and has free disk space, then try again."
                    .to_owned(),
            ),
            Self::OperationFailed { .. }
            | Self::ConfirmClearHistory { .. }
            | Self::Notice { .. } => None,
        }
    }

    /// Visual severity level.
    #[must_use]
    pub fn severity(&self) -> AlertSeverity {
        match self {
            Self::MissingAudioBackend { .. }
            | Self::BrokenAudioBackend { .. }
            | Self::NoSoundDevice
            | Self::PlaybackFailed { .. }
            | Self::StorageFailed { .. }
            | Self::OperationFailed { .. } => AlertSeverity::Error,
            Self::DirectoryUnavailable { .. }
            | Self::LoginItemNeedsApproval { .. }
            | Self::ConfirmClearHistory { .. } => AlertSeverity::Warning,
            Self::Notice { .. } => AlertSeverity::Info,
        }
    }

    /// Ordered actions to offer for this alert.
    #[must_use]
    pub fn actions(&self) -> Vec<AlertAction> {
        match self {
            Self::MissingAudioBackend { .. } => audio_backend_install_command()
                .map(|_| AlertAction::CopyInstallCommand)
                .into_iter()
                .chain([
                    AlertAction::OpenPlayerDownload,
                    AlertAction::Retry,
                    AlertAction::Dismiss,
                ])
                .collect(),
            Self::NoSoundDevice => vec![AlertAction::Retry, AlertAction::Dismiss],
            Self::BrokenAudioBackend { .. } | Self::PlaybackFailed { .. } => vec![
                AlertAction::Retry,
                AlertAction::CopyDetails,
                AlertAction::ExportDiagnostics,
                AlertAction::Dismiss,
            ],
            Self::DirectoryUnavailable { .. } => vec![
                AlertAction::Retry,
                AlertAction::CopyDetails,
                AlertAction::Dismiss,
            ],
            Self::LoginItemNeedsApproval { .. } => vec![
                AlertAction::OpenLoginItemsSettings,
                AlertAction::CopyDetails,
                AlertAction::Dismiss,
            ],
            Self::StorageFailed { .. } => vec![
                AlertAction::RevealDataFolder,
                AlertAction::ExportDiagnostics,
                AlertAction::CopyDetails,
                AlertAction::Dismiss,
            ],
            Self::OperationFailed { .. } => vec![
                AlertAction::CopyDetails,
                AlertAction::ExportDiagnostics,
                AlertAction::Dismiss,
            ],
            Self::ConfirmClearHistory { .. } => {
                vec![AlertAction::ConfirmClearHistory, AlertAction::Dismiss]
            }
            Self::Notice { .. } => vec![AlertAction::Dismiss],
        }
    }

    /// Sanitized technical details suitable for copying to the clipboard.
    #[must_use]
    pub fn copyable_details(&self) -> Option<String> {
        match self {
            Self::MissingAudioBackend { details } => {
                let mut text = format!(
                    "Install command: {}",
                    audio_backend_install_command().unwrap_or("unknown for this system")
                );
                if let Some(raw) = details.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    text.push('\n');
                    text.push_str(&sanitize_diagnostic_text(raw));
                }
                Some(text)
            }
            Self::PlaybackFailed {
                station_name,
                details,
                ..
            } => Some(format!(
                "Station: {station_name}\nDetails: {}",
                sanitize_diagnostic_text(details.trim())
            )),
            Self::BrokenAudioBackend { details } | Self::DirectoryUnavailable { details } => {
                Some(sanitize_diagnostic_text(details.trim()))
            }
            Self::LoginItemNeedsApproval { details } => {
                let base =
                    "Login item requires approval in System Settings > General > Login Items.";
                let extra = details
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(sanitize_diagnostic_text);
                Some(match extra {
                    Some(raw) => format!("{base}\n{raw}"),
                    None => base.to_owned(),
                })
            }
            Self::StorageFailed { operation, details }
            | Self::OperationFailed {
                operation, details, ..
            } => Some(format!(
                "Operation: {operation}\nDetails: {}",
                sanitize_diagnostic_text(details.trim())
            )),
            Self::NoSoundDevice | Self::ConfirmClearHistory { .. } | Self::Notice { .. } => None,
        }
    }
}

fn strip_station_name(details: &str, station_name: &str) -> String {
    if station_name.is_empty() {
        return details.to_owned();
    }
    if let Some(reason) = details
        .strip_prefix("could not play ")
        .and_then(|rest| rest.strip_prefix(station_name))
        .and_then(|rest| rest.strip_prefix(": "))
    {
        return reason.to_owned();
    }
    if let Some(reason) = details
        .strip_prefix(station_name)
        .and_then(|rest| rest.strip_prefix(" stopped: "))
    {
        return reason.to_owned();
    }
    let mut out = String::with_capacity(details.len());
    let mut cursor = 0;
    while let Some(offset) = details[cursor..].find(station_name) {
        let start = cursor + offset;
        let end = start + station_name.len();
        let before_ok = details[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = details[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before_ok && after_ok {
            out.push_str(&details[cursor..start]);
            cursor = end;
        } else {
            let step = details[start..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&details[cursor..start + step]);
            cursor = start + step;
        }
    }
    out.push_str(&details[cursor..]);
    out
}

fn infer_stream_failure_hint(station_name: &str, stream_details: &str) -> PlaybackFailureHint {
    let without_name = strip_station_name(stream_details, station_name);
    let lower = without_name.to_ascii_lowercase();
    if lower.contains("401") || lower.contains("403") {
        PlaybackFailureHint::AuthRejected
    } else if lower.contains("404") || lower.contains("not found") {
        PlaybackFailureHint::StreamNotFound
    } else if lower.contains("timeout") || lower.contains("timed out") {
        PlaybackFailureHint::TimedOut
    } else {
        PlaybackFailureHint::Generic
    }
}

/// The alert for a playback `error`, with any credentials in it removed.
#[must_use]
pub fn classify_playback_error(station_name: &str, error: &PlaybackError) -> DisplayableAlert {
    let details = sanitize_diagnostic_text(error.to_string().trim());
    match error {
        PlaybackError::PlayerUnavailable(_) => DisplayableAlert::MissingAudioBackend {
            details: (!details.is_empty()).then_some(details),
        },
        PlaybackError::PlayerBroken(_) => DisplayableAlert::BrokenAudioBackend { details },
        PlaybackError::NoSoundDevice => DisplayableAlert::NoSoundDevice,
        PlaybackError::NoStationsConfigured | PlaybackError::StationNotFound(_) => {
            DisplayableAlert::PlaybackFailed {
                station_name: station_name.to_owned(),
                details,
                hint: PlaybackFailureHint::Generic,
            }
        }
        PlaybackError::StreamFailed(_) => {
            let hint = infer_stream_failure_hint(station_name, &details);
            DisplayableAlert::PlaybackFailed {
                station_name: station_name.to_owned(),
                details,
                hint,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AlertAction, AlertSeverity, DisplayableAlert, HistoryScope, audio_backend_install_command,
        classify_playback_error, linux_install_command,
    };
    use crate::domain::PlaybackError;

    #[test]
    fn classify_playback_error_detects_missing_audio_backend() {
        let alert = classify_playback_error(
            "KEXP",
            &PlaybackError::PlayerUnavailable(
                "Install mpv (recommended) or ffplay and make it available on PATH. mpv: not found"
                    .to_owned(),
            ),
        );
        assert!(matches!(
            alert,
            DisplayableAlert::MissingAudioBackend { .. }
        ));
        assert_eq!(alert.severity(), AlertSeverity::Error);
        assert_eq!(
            alert.actions().contains(&AlertAction::CopyInstallCommand),
            audio_backend_install_command().is_some()
        );
        assert!(alert.actions().contains(&AlertAction::OpenPlayerDownload));
        assert!(alert.actions().contains(&AlertAction::Retry));
        assert!(alert.copyable_details().unwrap().contains("not found"));
    }

    #[test]
    fn a_station_named_after_a_player_is_not_a_missing_player() {
        let alert = classify_playback_error(
            "Missing MPV Radio",
            &PlaybackError::StreamFailed(
                "could not play Missing MPV Radio: no stream started".to_owned(),
            ),
        );
        assert!(matches!(alert, DisplayableAlert::PlaybackFailed { .. }));
    }

    #[test]
    fn a_player_problem_does_not_blame_the_station() {
        for error in [
            PlaybackError::PlayerBroken(Some("libavcodec is missing".to_owned())),
            PlaybackError::NoSoundDevice,
        ] {
            let alert = classify_playback_error("KEXP", &error);
            assert!(!matches!(alert, DisplayableAlert::PlaybackFailed { .. }));
            assert!(!alert.message().contains("KEXP"));
            assert!(alert.actions().contains(&AlertAction::Retry));
            assert_eq!(
                alert.actions().contains(&AlertAction::CopyDetails),
                alert.copyable_details().is_some()
            );
        }
    }

    #[test]
    fn linux_install_command_follows_the_distribution() {
        let command = linux_install_command;
        assert_eq!(command("ID=fedora\n"), Some("sudo dnf install mpv"));
        assert_eq!(
            command("NAME=Pop\nID=pop\nID_LIKE=\"ubuntu debian\"\n"),
            Some("sudo apt install mpv")
        );
        assert_eq!(command("ID=arch\n"), Some("sudo pacman -S mpv"));
        assert_eq!(
            command("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n"),
            Some("sudo zypper install mpv")
        );
        assert_eq!(command("ID=steamos\nID_LIKE=arch\n"), None);
        assert_eq!(command(""), None);
    }

    #[test]
    fn classify_playback_error_sanitizes_credentials_in_playback_failure() {
        let alert = classify_playback_error(
            "SomaFM",
            &PlaybackError::StreamFailed(
                "HTTP 403 opening https://user:secret@radio.example/live?token=abc".to_owned(),
            ),
        );
        assert!(matches!(alert, DisplayableAlert::PlaybackFailed { .. }));
        let details = alert.copyable_details().unwrap();
        assert!(!details.contains("user:secret"));
        assert!(!details.contains("token=abc"));
        assert!(details.contains("https://radio.example/live"));
        let recovery = alert.recovery_suggestion().unwrap();
        assert!(recovery.contains("rejected the connection"));
        assert!(alert.actions().contains(&AlertAction::Retry));
        assert!(alert.actions().contains(&AlertAction::CopyDetails));
    }

    #[test]
    fn station_names_with_status_codes_and_station_not_found_do_not_misfire_recovery_hints() {
        let named = classify_playback_error(
            "404 Timeout 403 FM",
            &PlaybackError::StreamFailed(
                "could not play 404 Timeout 403 FM: no stream started".to_owned(),
            ),
        );
        assert!(
            named
                .recovery_suggestion()
                .unwrap()
                .contains("Retry playback, try another station")
        );

        let missing = classify_playback_error(
            "KEXP",
            &PlaybackError::StationNotFound(crate::domain::StationId::new("station-missing")),
        );
        assert!(
            missing
                .recovery_suggestion()
                .unwrap()
                .contains("Retry playback, try another station")
        );
    }

    #[test]
    fn short_station_names_do_not_corrupt_http_status_hints() {
        for (station_name, details, expected_hint) in [
            (
                "1",
                "could not play 1: HTTP 401 Unauthorized",
                "rejected the connection",
            ),
            (
                "0",
                "could not play 0: HTTP 403 Forbidden",
                "rejected the connection",
            ),
            ("4", "could not play 4: HTTP 404", "stream may have moved"),
            ("40", "could not play 40: HTTP 404", "stream may have moved"),
            (
                "out",
                "could not play out: connection timeout",
                "Check your internet connection",
            ),
        ] {
            let alert = classify_playback_error(
                station_name,
                &PlaybackError::StreamFailed(details.to_owned()),
            );
            let recovery = alert.recovery_suggestion().unwrap();
            assert!(
                recovery.contains(expected_hint),
                "station={station_name:?} details={details:?} recovery={recovery:?}"
            );
        }
    }

    #[test]
    fn station_name_matching_failure_keyword_preserves_reason_hint() {
        for (station_name, details, expected_hint) in [
            (
                "404",
                "could not play 404: HTTP 404",
                "stream may have moved",
            ),
            (
                "403",
                "could not play 403: HTTP 403 Forbidden",
                "rejected the connection",
            ),
            (
                "401",
                "401 stopped: HTTP 401 Unauthorized",
                "rejected the connection",
            ),
            (
                "timeout",
                "could not play timeout: connection timeout",
                "Check your internet connection",
            ),
            (
                "Radio: 404",
                "could not play Radio: 404: HTTP 404",
                "stream may have moved",
            ),
            (
                "404",
                "could not play 404: no stream started",
                "Retry playback, try another station",
            ),
        ] {
            let alert = classify_playback_error(
                station_name,
                &PlaybackError::StreamFailed(details.to_owned()),
            );
            let recovery = alert.recovery_suggestion().unwrap();
            assert!(
                recovery.contains(expected_hint),
                "station={station_name:?} details={details:?} recovery={recovery:?}"
            );
        }
    }

    #[test]
    fn alerts_expose_expected_severities_and_actions() {
        let dir = DisplayableAlert::DirectoryUnavailable {
            details: "timeout".to_owned(),
        };
        assert_eq!(dir.severity(), AlertSeverity::Warning);
        assert_eq!(
            dir.actions(),
            vec![
                AlertAction::Retry,
                AlertAction::CopyDetails,
                AlertAction::Dismiss,
            ]
        );

        let login = DisplayableAlert::LoginItemNeedsApproval { details: None };
        assert_eq!(login.severity(), AlertSeverity::Warning);
        assert!(
            login
                .actions()
                .contains(&AlertAction::OpenLoginItemsSettings)
        );

        let storage = DisplayableAlert::StorageFailed {
            operation: "save library".to_owned(),
            details: "permission denied".to_owned(),
        };
        assert_eq!(storage.severity(), AlertSeverity::Error);
        assert!(storage.actions().contains(&AlertAction::RevealDataFolder));

        let confirm = DisplayableAlert::ConfirmClearHistory {
            scope: HistoryScope::All,
            recent_count: 1,
            heard_count: 5,
        };
        assert_eq!(confirm.severity(), AlertSeverity::Warning);
        assert!(
            confirm
                .message()
                .contains("1 recent station and 5 heard tracks")
        );
        let tracks_only = DisplayableAlert::ConfirmClearHistory {
            scope: HistoryScope::HeardTracks,
            recent_count: 1,
            heard_count: 5,
        };
        assert!(!tracks_only.message().contains("station"));
        assert!(confirm.recovery_suggestion().is_none());
        assert!(confirm.copyable_details().is_none());
        assert!(AlertAction::ConfirmClearHistory.is_destructive());

        let import = DisplayableAlert::OperationFailed {
            operation: "Import Stations".to_owned(),
            suggestion: "Choose another file.".to_owned(),
            details: "https://user:secret@radio.example".to_owned(),
        };
        assert_eq!(import.title(), "Could Not Import Stations");
        assert!(!import.copyable_details().unwrap().contains("secret"));

        let notice = DisplayableAlert::Notice {
            title: "Updated".to_owned(),
            message: "You are up to date.".to_owned(),
        };
        assert_eq!(notice.severity(), AlertSeverity::Info);
        assert_eq!(notice.actions(), vec![AlertAction::Dismiss]);
        assert!(notice.recovery_suggestion().is_none());
        assert!(notice.copyable_details().is_none());
    }
}
