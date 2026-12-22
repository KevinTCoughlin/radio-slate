//! Typed user-facing alerts with decoupled recovery suggestions and actions.

use crate::infrastructure::diagnostics::sanitize_diagnostic_text;

/// Visual severity of a [`DisplayableAlert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertSeverity {
    Error,
    Warning,
    Info,
}

/// Action buttons associated with a [`DisplayableAlert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertAction {
    Retry,
    CopyDetails,
    CopyInstallCommand,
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

/// Recommended platform command for installing the `mpv` audio backend.
#[must_use]
pub fn audio_backend_install_command() -> &'static str {
    if cfg!(target_os = "macos") {
        "brew install mpv"
    } else if cfg!(windows) {
        "winget install --id=shinchiro.mpv -e"
    } else {
        "sudo apt install mpv"
    }
}

/// Typed alerts presented by the application layer with decoupled title,
/// message, recovery guidance, severity, copyable details, and actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayableAlert {
    MissingAudioBackend {
        details: Option<String>,
    },
    PlaybackFailed {
        station_name: String,
        details: String,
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
    ConfirmClearHistory {
        heard_count: usize,
    },
    Notice {
        title: String,
        message: String,
    },
}

impl DisplayableAlert {
    /// Short heading for the alert.
    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::MissingAudioBackend { .. } => "Audio Backend Not Found".to_owned(),
            Self::PlaybackFailed { .. } => "Playback Failed".to_owned(),
            Self::DirectoryUnavailable { .. } => "Station Directory Unavailable".to_owned(),
            Self::LoginItemNeedsApproval { .. } => "Login Item Needs Approval".to_owned(),
            Self::StorageFailed { .. } => "Could Not Save Data".to_owned(),
            Self::ConfirmClearHistory { .. } => "Clear Listening History?".to_owned(),
            Self::Notice { title, .. } => title.clone(),
        }
    }

    /// Concise explanation of what happened.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::MissingAudioBackend { .. } => {
                "ShoutKit needs mpv (recommended) or ffplay to play radio streams.".to_owned()
            }
            Self::PlaybackFailed { station_name, .. } => {
                format!("Could not play \"{station_name}\".")
            }
            Self::DirectoryUnavailable { .. } => {
                "The station directory could not be reached right now.".to_owned()
            }
            Self::LoginItemNeedsApproval { .. } => {
                "The operating system requires approval before ShoutKit can launch at login."
                    .to_owned()
            }
            Self::StorageFailed { operation, .. } => {
                format!("Failed to {operation}.")
            }
            Self::ConfirmClearHistory { heard_count } => match *heard_count {
                0 => "Your listening history is already empty.".to_owned(),
                1 => "This will permanently remove 1 heard track from your listening history."
                    .to_owned(),
                count => format!(
                    "This will permanently remove {count} heard tracks from your listening history."
                ),
            },
            Self::Notice { message, .. } => message.clone(),
        }
    }

    /// Actionable next-step guidance decoupled from the primary error message.
    #[must_use]
    pub fn recovery_suggestion(&self) -> Option<String> {
        match self {
            Self::MissingAudioBackend { .. } => Some(format!(
                "Install mpv by running `{}` and then retry playback.",
                audio_backend_install_command()
            )),
            Self::PlaybackFailed { details, .. } => {
                let lower = details.to_ascii_lowercase();
                if lower.contains("401") || lower.contains("403") {
                    Some(
                        "The stream rejected the connection. Check whether the station requires a subscription or updated URL."
                            .to_owned(),
                    )
                } else if lower.contains("404") || lower.contains("not found") {
                    Some(
                        "The stream endpoint may have moved. Try editing or replacing the station URL."
                            .to_owned(),
                    )
                } else if lower.contains("timeout") || lower.contains("timed out") {
                    Some(
                        "Check your internet connection and retry, or try another station."
                            .to_owned(),
                    )
                } else {
                    Some(
                        "Retry playback, try another station, or export diagnostics if the problem persists."
                            .to_owned(),
                    )
                }
            }
            Self::DirectoryUnavailable { .. } => Some(
                "Check your internet connection and try again. Your saved library remains available offline."
                    .to_owned(),
            ),
            Self::LoginItemNeedsApproval { .. } => Some(
                "Open System Settings > General > Login Items and allow ShoutKit to run in the background."
                    .to_owned(),
            ),
            Self::StorageFailed { .. } => Some(
                "Check that the data folder is writable and has free disk space, then try again."
                    .to_owned(),
            ),
            Self::ConfirmClearHistory { .. } | Self::Notice { .. } => None,
        }
    }

    /// Visual severity level.
    #[must_use]
    pub fn severity(&self) -> AlertSeverity {
        match self {
            Self::MissingAudioBackend { .. }
            | Self::PlaybackFailed { .. }
            | Self::StorageFailed { .. } => AlertSeverity::Error,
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
            Self::MissingAudioBackend { .. } => vec![
                AlertAction::CopyInstallCommand,
                AlertAction::CopyDetails,
                AlertAction::ExportDiagnostics,
                AlertAction::Dismiss,
            ],
            Self::PlaybackFailed { .. } => vec![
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
                let mut text = format!("Install command: {}", audio_backend_install_command());
                if let Some(raw) = details.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    text.push('\n');
                    text.push_str(&sanitize_diagnostic_text(raw));
                }
                Some(text)
            }
            Self::PlaybackFailed {
                station_name,
                details,
            } => Some(format!(
                "Station: {station_name}\nDetails: {}",
                sanitize_diagnostic_text(details.trim())
            )),
            Self::DirectoryUnavailable { details } => {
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
            Self::StorageFailed { operation, details } => Some(format!(
                "Operation: {operation}\nDetails: {}",
                sanitize_diagnostic_text(details.trim())
            )),
            Self::ConfirmClearHistory { .. } | Self::Notice { .. } => None,
        }
    }
}

/// Classify a raw playback error into either [`DisplayableAlert::MissingAudioBackend`]
/// or [`DisplayableAlert::PlaybackFailed`], sanitizing any embedded credentials.
#[must_use]
pub fn classify_playback_error(station_name: &str, details: &str) -> DisplayableAlert {
    let lower = details.to_ascii_lowercase();
    let is_missing_backend = lower.contains("install mpv")
        || lower.contains("player unavailable")
        || ((lower.contains("mpv") || lower.contains("ffplay"))
            && (lower.contains("not found")
                || lower.contains("no such file")
                || lower.contains("missing")
                || lower.contains("unavailable")));

    let sanitized = sanitize_diagnostic_text(details.trim());
    if is_missing_backend {
        DisplayableAlert::MissingAudioBackend {
            details: (!sanitized.is_empty()).then_some(sanitized),
        }
    } else {
        DisplayableAlert::PlaybackFailed {
            station_name: station_name.to_owned(),
            details: sanitized,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AlertAction, AlertSeverity, DisplayableAlert, audio_backend_install_command,
        classify_playback_error,
    };

    #[test]
    fn classify_playback_error_detects_missing_audio_backend() {
        let alert = classify_playback_error(
            "KEXP",
            "Install mpv (recommended) or ffplay and make it available on PATH. mpv: not found",
        );
        assert!(matches!(
            alert,
            DisplayableAlert::MissingAudioBackend { .. }
        ));
        assert_eq!(alert.severity(), AlertSeverity::Error);
        assert!(alert.actions().contains(&AlertAction::CopyInstallCommand));
        assert!(alert.actions().contains(&AlertAction::ExportDiagnostics));
        let details = alert.copyable_details().unwrap();
        assert!(details.contains(audio_backend_install_command()));
    }

    #[test]
    fn classify_playback_error_sanitizes_credentials_in_playback_failure() {
        let alert = classify_playback_error(
            "SomaFM",
            "HTTP 403 opening https://user:secret@radio.example/live?token=abc",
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

        let confirm = DisplayableAlert::ConfirmClearHistory { heard_count: 5 };
        assert_eq!(confirm.severity(), AlertSeverity::Warning);
        assert!(confirm.message().contains("5 heard tracks"));
        assert!(confirm.recovery_suggestion().is_none());
        assert!(confirm.copyable_details().is_none());
        assert!(AlertAction::ConfirmClearHistory.is_destructive());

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
