//! Checking for a new version and installing it.

use gpui::{Context, Task};
use radio_slate::infrastructure::{RELEASES_API_URL, UpdateCheckState, evaluate_releases_json};

use super::{Desktop, http, settings, updater, updater::InstallSupport};

pub(super) enum UpdateFetch {
    Reading(http::BoundedFetch),
    Parsing { _task: Task<()> },
    Installing { _task: Task<()> },
}

impl Desktop {
    #[allow(dead_code, reason = "inspected by native desktop smoke tests")]
    pub(crate) fn include_prereleases(&self) -> bool {
        self.config.include_prereleases
    }

    pub(crate) fn toggle_include_prereleases(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update_fetch, Some(UpdateFetch::Installing { .. })) {
            return;
        }
        self.config.include_prereleases = !self.config.include_prereleases;
        self.save_settings();
        // Cancel any in-flight check so a response from the previous channel
        // cannot overwrite the new setting's state.
        self.update_fetch = None;
        self.update_state = UpdateCheckState::Idle;
        cx.notify();
    }

    #[allow(dead_code, reason = "inspected by native desktop smoke tests")]
    pub(crate) fn update_state(&self) -> &UpdateCheckState {
        &self.update_state
    }

    pub(crate) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_fetch.is_some() {
            return;
        }
        self.update_state = UpdateCheckState::Checking;
        match http::BoundedFetch::start(RELEASES_API_URL, http::FetchPolicy::GITHUB_RELEASES_API) {
            Ok(fetch) => {
                self.update_fetch = Some(UpdateFetch::Reading(fetch));
            }
            Err(error) => {
                tracing::warn!(%error, "failed to start update check");
                self.update_state = UpdateCheckState::Failed {
                    message: error.to_string(),
                };
            }
        }
        cx.notify();
    }

    pub(super) fn poll_updates(&mut self, cx: &mut Context<Self>) {
        let Some(UpdateFetch::Reading(fetch)) = &mut self.update_fetch else {
            return;
        };
        match fetch.poll() {
            Ok(None) => {}
            Ok(Some(bytes)) => match String::from_utf8(bytes) {
                Ok(raw) => self.evaluate_update_payload(raw, cx),
                Err(_) => {
                    self.update_fetch = None;
                    self.update_state = UpdateCheckState::Failed {
                        message: "Response was not valid UTF-8.".to_owned(),
                    };
                    cx.notify();
                }
            },
            Err(error) => {
                tracing::warn!(%error, "update check request failed");
                self.update_fetch = None;
                self.update_state = UpdateCheckState::Failed {
                    message: error.to_string(),
                };
                cx.notify();
            }
        }
    }

    pub(crate) fn evaluate_update_payload(&mut self, raw_json: String, cx: &mut Context<Self>) {
        self.update_state = UpdateCheckState::Checking;
        let include_prereleases = self.config.include_prereleases;
        let current_version = settings::current_app_version();
        let task = cx.spawn(async move |this, cx| {
            let (result, support) = cx
                .background_executor()
                .spawn(async move {
                    let result =
                        evaluate_releases_json(&raw_json, current_version, include_prereleases);
                    let support = matches!(result, Ok(UpdateCheckState::UpdateAvailable { .. }))
                        .then(InstallSupport::detect);
                    (result, support)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.update_fetch = None;
                if let Some(support) = support {
                    this.install_support = support;
                }
                this.update_state = match result {
                    Ok(state) => state,
                    Err(message) => {
                        tracing::warn!(%message, "update check parse failed");
                        UpdateCheckState::Failed { message }
                    }
                };
                cx.notify();
            });
        });
        self.update_fetch = Some(UpdateFetch::Parsing { _task: task });
        cx.notify();
    }

    pub(crate) fn install_available_update(&mut self, cx: &mut Context<Self>) {
        if self.update_fetch.is_some() {
            return;
        }
        let UpdateCheckState::UpdateAvailable { latest, .. } = self.update_state.clone() else {
            return;
        };
        let Some(asset) = latest.asset.clone() else {
            self.update_state = UpdateCheckState::Failed {
                message: "No downloadable release asset matched this platform.".to_owned(),
            };
            cx.notify();
            return;
        };
        // The button is not shown for any other kind of copy.
        let InstallSupport::InPlace(target) = self.install_support.clone() else {
            return;
        };

        self.update_state = UpdateCheckState::Downloading {
            latest: latest.clone(),
        };
        let task = cx.spawn(async move |this, cx| {
            let downloaded = cx
                .background_executor()
                .spawn(async move { updater::download_release_archive(&asset) })
                .await;
            let staged = match downloaded {
                Ok(staged) => staged,
                Err(error) => {
                    let message = format!("{error:#}");
                    let _ = this.update(cx, |this, cx| {
                        tracing::warn!(%message, "update download failed");
                        this.update_fetch = None;
                        this.update_state = UpdateCheckState::Failed { message };
                        cx.notify();
                    });
                    return;
                }
            };

            let _ = this.update(cx, |this, cx| {
                this.update_state = UpdateCheckState::Installing {
                    latest: latest.clone(),
                };
                cx.notify();
            });

            let installed = cx
                .background_executor()
                .spawn(async move { updater::verify_and_install_staged(&staged, &target) })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.update_fetch = None;
                this.update_state = match installed {
                    Ok(relaunch_target) => UpdateCheckState::ReadyToRelaunch {
                        latest,
                        relaunch_target,
                    },
                    Err(error) => {
                        let message = format!("{error:#}");
                        tracing::warn!(%message, "update installation failed");
                        UpdateCheckState::Failed { message }
                    }
                };
                cx.notify();
            });
        });
        self.update_fetch = Some(UpdateFetch::Installing { _task: task });
        cx.notify();
    }

    pub(crate) fn relaunch_after_update(&mut self, cx: &mut Context<Self>) {
        let UpdateCheckState::ReadyToRelaunch {
            relaunch_target, ..
        } = self.update_state.clone()
        else {
            return;
        };
        let _ = self.player.stop();
        if let Err(error) = updater::relaunch(&relaunch_target) {
            let message = format!("{error:#}");
            tracing::warn!(%message, "relaunch after update failed");
            self.update_state = UpdateCheckState::Failed { message };
            cx.notify();
            return;
        }
        cx.quit();
    }
}
