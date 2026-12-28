//! The saved stations: bookmarks, undo, import, export and what happens when the
//! file cannot be read.

use std::{path::Path, time::Instant};

use anyhow::Result;
use gpui::{ClipboardItem, Context, Window};
use radio_slate::{
    application::{DisplayableAlert, HistoryScope},
    domain::{Station, StationRepository},
    infrastructure::{
        JsonStationRepository,
        import_export::{export_to_json, export_to_m3u, export_to_path, import_from_path},
    },
};

use super::{Desktop, RecentView, Tab, Toast, UNDO_TIME, station_count};

pub(super) struct LibraryImportSummary {
    pub(super) library: Vec<Station>,
    pub(super) parsed: usize,
    pub(super) added: usize,
    pub(super) skipped: usize,
}

impl LibraryImportSummary {
    fn status_message(&self) -> String {
        if self.added > 0 {
            let added = station_count(self.added);
            if self.skipped > 0 {
                format!(
                    "Added {added}. Skipped {} that could not be read.",
                    self.skipped
                )
            } else {
                format!("Added {added} to your library.")
            }
        } else if self.parsed > 0 {
            "Every station in that file is already in your library.".to_owned()
        } else {
            "That file has no stations ShoutKit can play.".to_owned()
        }
    }
}

pub(super) fn import_stations_into_store(
    store_path: &Path,
    import_path: &Path,
) -> Result<LibraryImportSummary> {
    let report = import_from_path(import_path)?;
    let parsed = report.stations.len();
    let skipped = report.skipped.len();
    let mut repo = JsonStationRepository::open(store_path)?;
    let added = repo.add_many(report.stations)?;
    Ok(LibraryImportSummary {
        library: repo.list(),
        parsed,
        added,
        skipped,
    })
}

// Reopen before edits so CLI imports since launch survive a bookmark change.
/// The library afterwards, and the entry a removal took out of it with its
/// place. That entry can differ from `station`, which only shares its stream.
pub(super) type LibraryChange = (Vec<Station>, Option<(usize, Station)>);

pub(super) fn change_library(path: &Path, station: Station, save: bool) -> Result<LibraryChange> {
    let mut repo = JsonStationRepository::open(path)?;
    let existing = repo
        .list()
        .into_iter()
        .enumerate()
        .find(|(_, s)| s.url == station.url);
    let mut removed = None;
    match (save, existing) {
        (true, None) => {
            repo.add(station)?;
        }
        (false, Some(entry)) => {
            repo.remove(&entry.1.id)?;
            removed = Some(entry);
        }
        _ => {}
    }
    Ok((repo.list(), removed))
}

pub(super) fn restore_to_library(
    path: &Path,
    index: usize,
    station: Station,
) -> Result<Vec<Station>> {
    let mut repo = JsonStationRepository::open(path)?;
    if !repo.list().iter().any(|s| s.url == station.url) {
        repo.insert(index, station)?;
    }
    Ok(repo.list())
}

/// The saved stations, and why they could not be read, if so. ShoutKit opens
/// either way: exiting would look like nothing happened. The file is safe, as
/// a damaged one was moved aside, and saving over a newer one fails.
pub(super) fn open_library(path: &Path) -> (Vec<Station>, Option<anyhow::Error>) {
    match JsonStationRepository::open(path) {
        Ok(repo) => {
            if let Some(warning) = repo.skipped_warning() {
                tracing::warn!("{warning}");
            }
            (repo.list(), None)
        }
        Err(error) => {
            tracing::error!(%error, "could not open the station library");
            let library = JsonStationRepository::open(path).map_or_default(|repo| repo.list());
            (library, Some(error))
        }
    }
}

pub(super) fn reload_library_or_fallback(path: &Path, fallback: Vec<Station>) -> Vec<Station> {
    if !path.exists() {
        return fallback;
    }
    JsonStationRepository::open(path).map_or(fallback, |repo| repo.list())
}

impl Desktop {
    pub(super) fn set_library(&mut self, library: Vec<Station>, cx: &mut Context<Self>) {
        self.saved_urls = library.iter().map(|s| s.url.clone()).collect();
        self.library = library;
        if self.tab == Tab::Library {
            self.rows = self.matching_rows(cx);
            self.list_cursor = self.list_cursor.min(self.rows.len().saturating_sub(1));
        }
        self.refresh_rail_rows(cx);
        self.clear_transient_alert();
    }

    pub(super) fn is_saved(&self, station: &Station) -> bool {
        self.saved_urls.contains(&station.url)
    }

    pub(super) fn save_rail_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(station) = self.rail_rows.get(index).cloned() {
            self.save(station, cx);
        }
    }

    pub(super) fn save_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(station) = self.rows.get(index).cloned() {
            self.save(station, cx);
        }
    }

    pub(super) fn clear_recents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_clear_history(
            match self.recent_view {
                RecentView::Stations => HistoryScope::RecentStations,
                RecentView::Tracks => HistoryScope::HeardTracks,
            },
            window,
            cx,
        );
    }

    pub(crate) fn request_clear_history(
        &mut self,
        scope: HistoryScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.alert = Some(DisplayableAlert::ConfirmClearHistory {
            scope,
            recent_count: self.app_state.recent_stations.len(),
            heard_count: self.app_state.heard_tracks.len(),
        });
        if window.last_input_was_keyboard() {
            self.cancel_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn clear_history(&mut self, scope: HistoryScope, cx: &mut Context<Self>) {
        if scope != HistoryScope::HeardTracks {
            self.app_state.recent_stations.clear();
            self.app_state.last_station_url = None;
        }
        if scope != HistoryScope::RecentStations {
            self.app_state.heard_tracks.clear();
        }
        if let Err(error) = self.store.save_state(&self.app_state) {
            self.set_storage_error("clear history", &error);
        } else {
            self.alert = None;
            self.set_notice(match scope {
                HistoryScope::RecentStations => "Removed your recent stations.",
                HistoryScope::HeardTracks => "Removed your heard tracks.",
                HistoryScope::All => "Removed your recent stations and heard tracks.",
            });
        }
        if self.tab == Tab::Recent {
            self.filter(cx);
        }
        self.refresh_rail_rows(cx);
    }

    pub(super) fn save(&mut self, station: Station, cx: &mut Context<Self>) {
        let saved = self.is_saved(&station);
        match change_library(&self.path, station, !saved) {
            Ok((library, removed)) => {
                self.set_library(library, cx);
                self.toast = removed.map(|removed| Toast {
                    message: format!("Removed {} from your library.", removed.1.name),
                    until: Instant::now() + UNDO_TIME,
                    removed: Some(removed),
                });
            }
            Err(error) => self.set_storage_error("update library", &error),
        }
        cx.notify();
    }

    /// The row under the list cursor while the list has the focus, else the
    /// rail cursor when the rail has focus, else the station on the deck.
    pub(super) fn toggle_saved(&mut self, window: &Window, cx: &mut Context<Self>) {
        let in_list = self.list_focus.is_focused(window)
            && self.tab != Tab::NowPlaying
            && !self.showing_tracks();
        let in_rail = self.rail_list_focus.is_focused(window);
        let station = if in_list {
            self.rows.get(self.list_cursor).cloned()
        } else if in_rail {
            self.rail_rows.get(self.rail_cursor).cloned()
        } else {
            None
        }
        .unwrap_or_else(|| self.player.current.clone());
        self.save(station, cx);
    }

    pub(super) fn undo_removal(&mut self, cx: &mut Context<Self>) {
        if let Some((index, station)) = self.toast.take().and_then(|toast| toast.removed) {
            match restore_to_library(&self.path, index, station) {
                Ok(library) => self.set_library(library, cx),
                Err(error) => self.set_storage_error("update library", &error),
            }
        }
        cx.notify();
    }

    pub(crate) fn import_library_dialog(&mut self, window: &Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Import Radio Stations")
            .add_filter("Playlists & Backups", &["pls", "m3u", "m3u8", "json"])
            .set_parent(window)
            .pick_file();
        let store_path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let Some(handle) = dialog.await else {
                return;
            };
            let import_path = handle.path().to_path_buf();
            let result = cx
                .background_executor()
                .spawn(async move { import_stations_into_store(&store_path, &import_path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(summary) => {
                        let status = summary.status_message();
                        let added = summary.added;
                        let parsed = summary.parsed;
                        let skipped = summary.skipped;
                        this.saved_urls = summary.library.iter().map(|s| s.url.clone()).collect();
                        this.library = summary.library;
                        if this.tab == Tab::Library {
                            this.filter(cx);
                        }
                        this.refresh_rail_rows(cx);
                        tracing::info!(added, parsed, skipped, "imported station library file");
                        this.set_notice(status);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "library import failed");
                        this.set_operation_error(
                            "Import Stations",
                            "Choose a PLS, M3U or JSON file with radio stations in it.",
                            &error,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn export_library_dialog(&mut self, window: &Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Save Station Library")
            .set_file_name("shoutkit-favorites.json")
            .add_filter("JSON Backup", &["json"])
            .add_filter("M3U Playlist", &["m3u", "m3u8"])
            .set_parent(window)
            .save_file();
        let stations = self.library.clone();
        let count = stations.len();
        cx.spawn(async move |this, cx| {
            let Some(handle) = dialog.await else {
                return;
            };
            let export_path = handle.path().to_path_buf();
            let display_name = handle.file_name();
            let result = cx
                .background_executor()
                .spawn(async move { export_to_path(&stations, &export_path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        tracing::info!(count, "exported station library backup");
                        this.set_notice(format!(
                            "Saved {} to {display_name}.",
                            station_count(count)
                        ));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "library backup failed");
                        this.set_operation_error(
                            "Save the Backup",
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

    pub(crate) fn copy_library_m3u(&mut self, cx: &mut Context<Self>) {
        let playlist = export_to_m3u(&self.library);
        cx.write_to_clipboard(ClipboardItem::new_string(playlist));
        self.set_notice(format!(
            "Copied {} as an M3U playlist.",
            station_count(self.library.len())
        ));
        cx.notify();
    }

    pub(crate) fn copy_library_json(&mut self, cx: &mut Context<Self>) {
        match export_to_json(&self.library) {
            Ok(json) => {
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                self.set_notice(format!(
                    "Copied {} as JSON.",
                    station_count(self.library.len())
                ));
            }
            Err(error) => {
                self.set_operation_error(
                    "Copy the Library",
                    "Try saving a backup instead.",
                    &error,
                );
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{super::directory, *};

    #[test]
    fn bookmark_keeps_other_library_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("stations.json");
        let picks = directory::featured()?;
        change_library(&path, picks[0].clone(), true)?;
        JsonStationRepository::open(&path)?.add(picks[1].clone())?;
        let (remaining, _) = change_library(&path, picks[0].clone(), false)?;
        assert!(remaining.contains(&picks[1]));
        assert!(!remaining.contains(&picks[0]));
        assert_eq!(JsonStationRepository::open(&path)?.list(), remaining);
        Ok(())
    }

    #[test]
    fn a_library_that_cannot_be_read_is_reported_and_kept() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("stations.json");

        std::fs::write(&path, "not json")?;
        let (library, problem) = open_library(&path);
        assert_eq!(library.len(), 1, "a new library starts with one station");
        assert!(problem.is_some_and(|error| error.to_string().contains("moved aside")));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("stations.json.bak"))?,
            "not json"
        );

        let newer = r#"{"version":99,"stations":[]}"#;
        std::fs::write(&path, newer)?;
        let (library, problem) = open_library(&path);
        assert!(library.is_empty());
        assert!(problem.is_some());
        assert!(change_library(&path, directory::featured()?[0].clone(), true).is_err());
        assert_eq!(std::fs::read_to_string(&path)?, newer);
        Ok(())
    }

    #[test]
    fn undo_puts_the_same_entry_back_where_it_was() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("stations.json");
        let picks = directory::featured()?;
        for station in &picks[..3] {
            change_library(&path, station.clone(), true)?;
        }
        let before = JsonStationRepository::open(&path)?.list();
        // The same stream under the name a search would give it.
        let found = Station::new("Another Name", picks[1].url.as_ref(), "Other")
            .map_err(anyhow::Error::msg)?;
        let (_, removed) = change_library(&path, found, false)?;
        let (index, station) = removed.ok_or_else(|| anyhow::anyhow!("nothing was removed"))?;
        assert_eq!(station, picks[1]);
        assert_eq!(before[index], station);
        assert_eq!(restore_to_library(&path, index, station)?, before);
        Ok(())
    }

    #[test]
    fn import_stations_into_store_adds_and_deduplicates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store_path = dir.path().join("stations.json");
        let import_path = dir.path().join("import.m3u");
        std::fs::write(
            &import_path,
            "#EXTM3U\n#EXTINF:-1,Import One\nhttps://example.test/one.mp3\n",
        )?;

        let first = import_stations_into_store(&store_path, &import_path)?;
        assert_eq!(first.parsed, 1);
        assert_eq!(first.added, 1);
        assert_eq!(first.skipped, 0);

        let second = import_stations_into_store(&store_path, &import_path)?;
        assert_eq!(second.parsed, 1);
        assert_eq!(second.added, 0);
        Ok(())
    }

    #[test]
    fn reload_library_or_fallback_reads_latest_edits_from_disk() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("stations.json");
        let picks = directory::featured()?;
        change_library(&path, picks[0].clone(), true)?;

        let stale = vec![picks[1].clone()];
        let reloaded = reload_library_or_fallback(&path, stale.clone());
        assert!(reloaded.contains(&picks[0]));
        assert!(!reloaded.contains(&picks[1]));

        let missing = dir.path().join("does-not-exist.json");
        let fallback = reload_library_or_fallback(&missing, stale.clone());
        assert_eq!(fallback, stale);
        assert!(!missing.exists());
        Ok(())
    }
}
