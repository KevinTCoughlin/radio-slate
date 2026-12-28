//! Finding stations: directory search, genres and the popular list.

use std::{
    collections::HashSet,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use gpui::{Context, ScrollStrategy, Task, Window};
use radio_slate::{application::DisplayableAlert, config::PopularCache, domain::Station};

use super::{Desktop, Tab, directory};

#[derive(Clone)]
pub(super) enum SearchQuery {
    Name(String),
    Genre(&'static str),
}

/// A Discover search set aside while another tab is showing.
pub(super) struct SavedSearch {
    pub(super) text: String,
    pub(super) genre: Option<&'static str>,
    pub(super) rows: Vec<Station>,
    /// Still loading, or failed, so ask again on return.
    pub(super) unfinished: Option<SearchQuery>,
}

pub(super) enum DirectorySearch {
    Reading(directory::Search),
    Parsing { _task: Task<()> },
}

pub(super) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(super) fn merge_stations(base: &mut Vec<Station>, incoming: Vec<Station>) {
    for station in incoming {
        if !base.iter().any(|s| s.url == station.url) {
            base.push(station);
        }
    }
}

const MAX_STATION_META_ENTRIES: usize = 512;

impl Desktop {
    pub(super) fn record_station_meta(&mut self, entries: Vec<(String, directory::StationMeta)>) {
        let mut pruned_this_batch = false;
        for (url, meta) in entries {
            if !self.station_meta.contains_key(&url)
                && self.station_meta.len() >= MAX_STATION_META_ENTRIES
            {
                if !pruned_this_batch {
                    pruned_this_batch = true;
                    let keep: HashSet<&str> = self
                        .featured
                        .iter()
                        .chain(&self.library)
                        .chain(&self.app_state.recent_stations)
                        .chain(&self.rows)
                        .map(|s| s.url.as_str())
                        .collect();
                    self.station_meta
                        .retain(|key, _| keep.contains(key.as_str()));
                }
                if self.station_meta.len() >= MAX_STATION_META_ENTRIES {
                    continue;
                }
            }
            self.station_meta.insert(url, meta);
        }
    }

    pub(super) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        if self.tab != Tab::Discover || self.search.is_some() {
            return;
        }
        self.active_genre = None;
        self.start_directory_query(&SearchQuery::Name(query), 0, cx);
    }

    pub(super) fn select_genre(
        &mut self,
        genre: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settle_focus(window, cx);
        let unchanged = match genre {
            Some(_) => self.active_genre == genre && self.showing_results,
            None => !self.showing_results && self.input.read(cx).value().is_empty(),
        };
        if unchanged && self.last_failed_query.is_none() {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        let Some(tag) = genre else {
            self.filter(cx);
            return;
        };
        self.active_genre = Some(tag);
        self.start_directory_query(&SearchQuery::Genre(tag), 0, cx);
    }

    pub(super) fn start_directory_query(
        &mut self,
        query: &SearchQuery,
        mirror_index: usize,
        cx: &mut Context<Self>,
    ) {
        self.showing_results = true;
        self.rows.clear();
        self.list_cursor = 0;
        self.clear_transient_alert();
        self.search_query = Some(query.clone());
        self.last_failed_query = None;
        self.search_mirror = mirror_index;
        let started = match query {
            SearchQuery::Name(name) => directory::Search::start(name, mirror_index),
            SearchQuery::Genre(tag) => directory::Search::by_genre(tag, mirror_index),
        };
        match started {
            Ok(search) => {
                self.search = Some(DirectorySearch::Reading(search));
                cx.notify();
            }
            Err(error) => self.finish_search(Err(error), cx),
        }
    }

    pub(crate) fn retry_failed_search(&mut self, cx: &mut Context<Self>) {
        if self.search.is_some() {
            return;
        }
        let Some(query) = self.last_failed_query.clone() else {
            return;
        };
        self.start_directory_query(&query, 0, cx);
    }

    pub(super) fn poll_search(&mut self, cx: &mut Context<Self>) {
        let Some(DirectorySearch::Reading(search)) = &mut self.search else {
            return;
        };
        match search.poll() {
            Ok(None) => {}
            Ok(Some(bytes)) => {
                // Keep JSON decoding off the UI thread. Edits also discard this task's result.
                let task = cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { directory::parse_stations_with_meta(&bytes) })
                        .await;
                    let _ = this.update(cx, |this, cx| this.finish_search(result, cx));
                });
                self.search = Some(DirectorySearch::Parsing { _task: task });
            }
            Err(error) => self.finish_search(Err(error), cx),
        }
    }

    pub(super) fn finish_search(
        &mut self,
        result: Result<directory::ParsedStations>,
        cx: &mut Context<Self>,
    ) {
        self.search = None;
        match result {
            Ok((rows, meta)) => {
                self.search_query = None;
                self.last_failed_query = None;
                self.rows = rows;
                self.record_station_meta(meta);
                self.prefetch_visible_favicons();
            }
            Err(error) => {
                tracing::warn!(
                    mirror = self.search_mirror,
                    %error,
                    "radio browser request failed"
                );
                let next_mirror = self.search_mirror + 1;
                if next_mirror < directory::MIRROR_COUNT
                    && let Some(query) = self.search_query.clone()
                {
                    self.start_directory_query(&query, next_mirror, cx);
                    return;
                }
                self.last_failed_query = self.search_query.take();
                let details = error.to_string();
                self.set_last_error(format!("Radio Browser unavailable: {details}"));
                self.alert = Some(DisplayableAlert::DirectoryUnavailable { details });
            }
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub(super) fn poll_popular(&mut self, cx: &mut Context<Self>) {
        let Some(DirectorySearch::Reading(search)) = &mut self.popular_fetch else {
            return;
        };
        match search.poll() {
            Ok(None) => {}
            Ok(Some(bytes)) => {
                let task = cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { directory::parse_stations_with_meta(&bytes) })
                        .await;
                    let _ = this.update(cx, |this, cx| this.finish_popular(result, cx));
                });
                self.popular_fetch = Some(DirectorySearch::Parsing { _task: task });
            }
            Err(_) => {
                self.retry_or_drop_popular();
            }
        }
    }

    pub(super) fn retry_or_drop_popular(&mut self) {
        let next = self.popular_mirror + 1;
        if next < directory::MIRROR_COUNT
            && let Ok(search) = directory::Search::top_stations(next)
        {
            self.popular_mirror = next;
            self.popular_fetch = Some(DirectorySearch::Reading(search));
        } else {
            self.popular_fetch = None;
        }
    }

    pub(super) fn finish_popular(
        &mut self,
        result: Result<directory::ParsedStations>,
        cx: &mut Context<Self>,
    ) {
        self.popular_fetch = None;
        let Ok((popular, meta)) = result else {
            self.retry_or_drop_popular();
            return;
        };
        if popular.is_empty() {
            return;
        }
        self.record_station_meta(meta);
        let _ = self.store.save_popular_cache(&PopularCache {
            fetched_unix_secs: now_unix_secs(),
            stations: popular.clone(),
        });
        let queue_is_featured = self.play_queue == self.featured;
        merge_stations(&mut self.featured, popular);
        if queue_is_featured {
            self.play_queue.clone_from(&self.featured);
        }
        if self.rail_scope == super::RailScope::Picks {
            self.refresh_rail_rows(cx);
        }
        if self.tab == Tab::Discover
            && !self.showing_results
            && self.search.is_none()
            && self.input.read(cx).value().trim().is_empty()
        {
            self.rows = self.featured.clone();
            self.prefetch_visible_favicons();
            cx.notify();
        }
    }

    /// Keep Discover's results for the way back, and stop loading into a list
    /// that is no longer on screen.
    pub(super) fn set_search_aside(&mut self, cx: &Context<Self>) {
        if self.tab != Tab::Discover || !self.showing_results {
            return;
        }
        self.search = None;
        let unfinished = self.search_query.take().or(self.last_failed_query.take());
        self.saved_search = Some(SavedSearch {
            text: self.input.read(cx).value().to_string(),
            genre: self.active_genre,
            rows: self.rows.clone(),
            unfinished,
        });
    }
}
