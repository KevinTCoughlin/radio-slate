//! What a bug report needs: the data folder, the log and diagnostics.

use std::path::PathBuf;

use gpui::{ClipboardItem, Context, Window};
use radio_slate::infrastructure::{
    DiagnosticsContext, build_diagnostics_report, log_file_path, reveal_in_file_manager,
};

use super::Desktop;

impl Desktop {
    pub(crate) fn copy_data_folder(&mut self, cx: &mut Context<Self>) {
        let target = self
            .store
            .config_dir()
            .map_or_else(|| self.path.clone(), PathBuf::from);
        cx.write_to_clipboard(ClipboardItem::new_string(target.display().to_string()));
        self.set_notice("Copied the data folder path.");
        cx.notify();
    }

    pub(crate) fn reveal_data_folder(&mut self, cx: &mut Context<Self>) {
        let target = self
            .store
            .config_dir()
            .map_or_else(|| self.path.clone(), PathBuf::from);
        if let Err(error) = reveal_in_file_manager(&target) {
            tracing::warn!(%error, path = %target.display(), "failed to reveal data folder");
            self.set_operation_error(
                "Open the Data Folder",
                "Copy its path and open it yourself.",
                &error,
            );
            cx.notify();
        }
    }

    pub(crate) fn reveal_log_file(&mut self, cx: &mut Context<Self>) {
        let Some(log_path) = log_file_path() else {
            self.set_notice("There is no log file yet.");
            cx.notify();
            return;
        };
        let target = if log_path.exists() {
            log_path
        } else if let Some(parent) = log_path.parent() {
            parent.to_path_buf()
        } else {
            log_path
        };
        if let Err(error) = reveal_in_file_manager(&target) {
            tracing::warn!(%error, path = %target.display(), "failed to reveal log file");
            self.set_operation_error(
                "Open the Log File",
                "Its location is in Settings, under Diagnostics.",
                &error,
            );
            cx.notify();
        }
    }

    pub(super) fn diagnostics_context(&self) -> DiagnosticsContext {
        let config_path = self.store.config_dir().map(|d| d.join("config.json"));
        DiagnosticsContext {
            config_path,
            log_path: log_file_path(),
            config: self.config.clone(),
            library_count: self.library.len(),
            recent_count: self.app_state.recent_stations.len(),
            heard_count: self.app_state.heard_tracks.len(),
            playback_state: self.playback_state_label().to_owned(),
            current_station_name: Some(self.player.current.name.clone()),
            current_station_url: Some(self.player.current.url.clone()),
            last_error: self.last_error.clone(),
            ..DiagnosticsContext::default()
        }
    }

    pub(crate) fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let ctx = self.diagnostics_context();
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move { build_diagnostics_report(&ctx) })
                .await;
            let _ = this.update(cx, |this, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(report));
                this.set_notice("Copied the diagnostics report.");
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn export_diagnostics_dialog(&mut self, window: &Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Export Diagnostics")
            .set_file_name("shoutkit-diagnostics.txt")
            .add_filter("Diagnostics Report", &["txt", "log"])
            .set_parent(window)
            .save_file();
        let ctx = self.diagnostics_context();
        cx.spawn(async move |this, cx| {
            let Some(handle) = dialog.await else {
                return;
            };
            let export_path = handle.path().to_path_buf();
            let display_name = handle.file_name();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let report = build_diagnostics_report(&ctx);
                    std::fs::write(&export_path, report)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        tracing::info!(file = %display_name, "exported diagnostics report");
                        this.set_notice(format!("Saved the diagnostics report to {display_name}."));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "diagnostics export failed");
                        this.set_operation_error(
                            "Export Diagnostics",
                            "Choose another folder and try again.",
                            &error,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
