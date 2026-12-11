use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::domain::{Station, StationId, StationRepository};

const DEFAULT_STATION_NAME: &str = "KEXP";
const DEFAULT_STATION_URL: &str = "http://live-mp3-128.kexp.org/kexp128.mp3";
const DEFAULT_STATION_GENRE: &str = "eclectic";
const STORE_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct StoreData {
    version: u32,
    stations: Vec<Station>,
}

/// A durable station repository that persists to a JSON file on disk.
///
/// On first creation (no file present) the KEXP stream is seeded as a
/// built-in fallback so the app is usable out of the box.  A `version`
/// field in the envelope allows forward-compatible migrations.
pub struct JsonStationRepository {
    path: PathBuf,
    stations: Vec<Station>,
}

impl JsonStationRepository {
    /// Open (or create) the store at `path`.
    ///
    /// * If the file does not exist the repository is seeded with the KEXP
    ///   built-in station and the file is **not** written yet (it is created
    ///   lazily on the first mutating call or an explicit [`save`]).
    /// * If the file exists in the legacy plain-array format (v0) it is
    ///   accepted as-is; the versioned envelope will be written on the next
    ///   [`save`] call, completing the migration.
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let mut stations = if path.exists() {
            let content = fs::read_to_string(&path)?;
            // Try the versioned envelope first, then fall back to the legacy
            // plain-array format (v0 → v1 migration).
            if let Ok(data) = serde_json::from_str::<StoreData>(&content) {
                if data.version != STORE_VERSION {
                    anyhow::bail!(
                        "station store at '{}' uses unsupported version {}",
                        path.display(),
                        data.version
                    );
                }
                data.stations
            } else if let Ok(legacy) = serde_json::from_str::<Vec<Station>>(&content) {
                legacy
            } else {
                anyhow::bail!(
                    "station store at '{}' has an unrecognised format",
                    path.display()
                );
            }
        } else {
            // First-time initialisation: seed with the KEXP built-in fallback.
            let kexp = Station::new(
                DEFAULT_STATION_NAME,
                DEFAULT_STATION_URL,
                DEFAULT_STATION_GENRE,
            )
            .map_err(|e| anyhow::anyhow!(e))?;
            vec![kexp]
        };

        for station in &mut stations {
            station.normalize();
            station.validate().map_err(anyhow::Error::msg)?;
        }
        rekey_duplicate_ids(&mut stations);

        Ok(Self { path, stations })
    }

    /// Return the platform-appropriate default path for the station store:
    /// `$XDG_CONFIG_HOME/radio-slate/stations.json` or
    /// `~/.config/radio-slate/stations.json`. An empty or relative
    /// `$XDG_CONFIG_HOME` is ignored, as the XDG Base Directory spec requires.
    pub fn default_path() -> anyhow::Result<PathBuf> {
        let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let config_root = if let Some(xdg) = xdg.filter(|p| p.is_absolute()) {
            xdg
        } else {
            let home = std::env::var("HOME")
                .map_err(|_| anyhow::anyhow!("HOME environment variable is not set"))?;
            PathBuf::from(home).join(".config")
        };
        Ok(config_root.join("radio-slate").join("stations.json"))
    }

    /// Persist the current state to disk, creating parent directories as needed.
    pub fn save(&self) -> anyhow::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = StoreData {
            version: STORE_VERSION,
            stations: self.stations.clone(),
        };
        let content = serde_json::to_string_pretty(&data)?;
        fs::write(&self.path, content)?;
        Ok(())
    }

    /// Add a station to the repository and persist immediately.
    ///
    /// If another stream already uses the station's id, the station gets
    /// the first free `-2`, `-3`, … suffix (see [`place_station`]).
    /// Returns the id it was stored under, or an error if the library
    /// already holds this stream under the same id or a suffixed one.
    pub fn add(&mut self, station: Station) -> anyhow::Result<StationId> {
        let Some(station) = place_station(&self.stations, station.clone()) else {
            anyhow::bail!(
                "station '{}' already exists in the library",
                station.id.as_ref()
            );
        };
        let id = station.id.clone();
        self.stations.push(station);
        self.save()?;
        Ok(id)
    }

    /// Remove the station with the given `id` and persist immediately.
    ///
    /// Returns `true` if a station was removed, `false` if nothing matched.
    pub fn remove(&mut self, id: &StationId) -> anyhow::Result<bool> {
        let before = self.stations.len();
        self.stations.retain(|s| s.id != *id);
        let removed = self.stations.len() < before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    /// Add multiple stations at once and persist once at the end.
    ///
    /// Stations already in the library (same id, or a suffixed one, with
    /// the same URL) are silently skipped; a different stream whose id is
    /// taken gets a suffixed id (see [`place_station`]).
    /// Returns the number of stations actually added.
    pub fn add_many(&mut self, stations: Vec<Station>) -> anyhow::Result<usize> {
        let mut added = 0usize;
        for station in stations {
            if let Some(station) = place_station(&self.stations, station) {
                self.stations.push(station);
                added += 1;
            }
        }
        if added > 0 {
            self.save()?;
        }
        Ok(added)
    }
}

/// Station ids derive from the name, so different streams can share one.
///
/// Returns `None` if `existing` already holds this stream (same URL) under
/// the station's id or one of its suffixed forms (`<id>-2`, `<id>-3`, …).
/// Otherwise returns the station under its own id if that is free, or under
/// the first free suffixed id. A station whose id is free keeps it, so ids
/// already stored in libraries never change.
fn place_station(existing: &[Station], mut station: Station) -> Option<Station> {
    let base = station.id.as_ref().to_string();
    let in_family = |id: &str| {
        id == base
            || id
                .strip_prefix(base.as_str())
                .and_then(|rest| rest.strip_prefix('-'))
                .and_then(|n| n.parse::<u32>().ok())
                .is_some_and(|n| n >= 2)
    };
    if existing
        .iter()
        .any(|s| s.url == station.url && in_family(s.id.as_ref()))
    {
        return None;
    }
    station.id = first_free_id(&base, |id| existing.iter().any(|s| s.id.as_ref() == id));
    Some(station)
}

/// `base` if it is not taken, else the first free `<base>-N` (N ≥ 2).
fn first_free_id(base: &str, is_taken: impl Fn(&str) -> bool) -> StationId {
    if !is_taken(base) {
        return StationId::new(base);
    }
    let mut n = 2u32;
    loop {
        let candidate = format!("{base}-{n}");
        if !is_taken(&candidate) {
            return StationId::new(candidate);
        }
        n += 1;
    }
}

/// Give every station after the first that shares an id a free suffixed id,
/// so each one can be selected. Unique ids, and the first holder of a
/// shared id, are left as they are.
fn rekey_duplicate_ids(stations: &mut [Station]) {
    let mut taken: HashSet<String> = stations.iter().map(|s| s.id.to_string()).collect();
    let mut seen: HashSet<String> = HashSet::new();
    for station in stations.iter_mut() {
        if seen.insert(station.id.to_string()) {
            continue;
        }
        let id = first_free_id(station.id.as_ref(), |id| taken.contains(id));
        taken.insert(id.to_string());
        seen.insert(id.to_string());
        station.id = id;
    }
}

impl StationRepository for JsonStationRepository {
    fn list(&self) -> Vec<Station> {
        self.stations.clone()
    }

    fn get(&self, id: &StationId) -> Option<Station> {
        self.stations.iter().find(|s| s.id == *id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn tmp_path(dir: &TempDir) -> PathBuf {
        dir.path().join("stations.json")
    }

    #[test]
    fn new_store_seeds_kexp_fallback_when_file_absent() {
        let dir = TempDir::new().unwrap();
        let repo = JsonStationRepository::open(tmp_path(&dir)).unwrap();
        let stations = repo.list();
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, DEFAULT_STATION_NAME);
        assert_eq!(stations[0].url, DEFAULT_STATION_URL);
    }

    #[test]
    fn save_and_reload_round_trips_stations() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);

        let station = Station::new("Test FM", "https://example.test/stream", "pop").unwrap();
        let mut repo = JsonStationRepository::open(&path).unwrap();
        repo.add(station.clone()).unwrap();

        let reloaded = JsonStationRepository::open(&path).unwrap();
        assert!(reloaded.list().iter().any(|s| s.id == station.id));
    }

    #[test]
    fn add_rejects_duplicate_station() {
        let dir = TempDir::new().unwrap();
        let mut repo = JsonStationRepository::open(tmp_path(&dir)).unwrap();
        let station = Station::new("Echo", "https://example.test/stream", "jazz").unwrap();
        repo.add(station.clone()).unwrap();
        let result = repo.add(station);
        assert!(result.is_err());
    }

    #[test]
    fn remove_deletes_station_and_persists() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        let station = Station::new("Echo", "https://example.test/stream", "jazz").unwrap();
        let id = station.id.clone();

        let mut repo = JsonStationRepository::open(&path).unwrap();
        repo.add(station).unwrap();
        let removed = repo.remove(&id).unwrap();
        assert!(removed);
        assert!(repo.get(&id).is_none());

        // Verify the deletion survived a reload.
        let reloaded = JsonStationRepository::open(&path).unwrap();
        assert!(reloaded.get(&id).is_none());
    }

    #[test]
    fn remove_returns_false_for_unknown_id() {
        let dir = TempDir::new().unwrap();
        let mut repo = JsonStationRepository::open(tmp_path(&dir)).unwrap();
        let id = StationId::new("station-nonexistent");
        assert!(!repo.remove(&id).unwrap());
    }

    #[test]
    fn migrates_legacy_plain_array_format() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);

        // Write a v0 plain-array file.
        let legacy_station =
            Station::new("Legacy FM", "https://example.test/legacy", "oldies").unwrap();
        let v0_json = serde_json::to_string(&vec![legacy_station.clone()]).unwrap();
        fs::write(&path, v0_json).unwrap();

        let repo = JsonStationRepository::open(&path).unwrap();
        assert_eq!(repo.list().len(), 1);
        assert_eq!(repo.list()[0].name, "Legacy FM");
    }

    #[test]
    fn rejects_unsupported_store_version() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        fs::write(&path, r#"{"version":2,"stations":[]}"#).unwrap();

        assert!(JsonStationRepository::open(&path).is_err());
    }

    #[test]
    fn add_many_skips_duplicates_and_returns_count() {
        let dir = TempDir::new().unwrap();
        let mut repo = JsonStationRepository::open(tmp_path(&dir)).unwrap();
        // The repo already has KEXP seeded.
        let kexp = repo.list()[0].clone();
        let new_station =
            Station::new("Fresh Radio", "https://example.test/fresh", "indie").unwrap();
        let count = repo.add_many(vec![kexp, new_station]).unwrap();
        assert_eq!(count, 1); // only the new one was inserted
    }

    #[test]
    fn add_many_keeps_different_streams_with_the_same_name() {
        let dir = TempDir::new().unwrap();
        let mut repo = JsonStationRepository::open(tmp_path(&dir)).unwrap();
        let first = Station::new("Radio", "http://a.test/1", "imported").unwrap();
        let second = Station::new("radio", "http://b.test/2", "imported").unwrap();
        let third = Station::new("Radio", "http://c.test/3", "imported").unwrap();

        let count = repo
            .add_many(vec![first.clone(), second.clone(), third.clone()])
            .unwrap();
        assert_eq!(count, 3);
        let id = |url: &str| {
            repo.list()
                .into_iter()
                .find(|s| s.url == url)
                .map(|s| s.id.to_string())
        };
        // The first keeps the id derived from its name.
        assert_eq!(id(&first.url).as_deref(), Some("station-radio"));
        assert_eq!(id(&second.url).as_deref(), Some("station-radio-2"));
        assert_eq!(id(&third.url).as_deref(), Some("station-radio-3"));

        // Importing the same playlist again adds nothing.
        assert_eq!(repo.add_many(vec![first, second, third]).unwrap(), 0);
        assert_eq!(repo.list().len(), 4);
    }

    #[test]
    fn add_skips_taken_suffixes_and_rejects_known_streams() {
        let dir = TempDir::new().unwrap();
        let mut repo = JsonStationRepository::open(tmp_path(&dir)).unwrap();
        repo.add(Station::new("Radio", "http://a.test/1", "g").unwrap())
            .unwrap();
        repo.add(Station::new("Radio 2", "http://z.test/9", "g").unwrap())
            .unwrap();

        let id = repo
            .add(Station::new("Radio", "http://b.test/2", "g").unwrap())
            .unwrap();
        assert_eq!(id.as_ref(), "station-radio-3");
        assert!(
            repo.add(Station::new("Radio", "http://b.test/2", "g").unwrap())
                .is_err()
        );
    }

    #[test]
    fn open_rekeys_duplicate_ids_so_each_station_is_selectable() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        fs::write(
            &path,
            r#"[{"id":"station-a","name":"A","url":"http://a.test/x","genre":"g"},
                {"id":"station-a","name":"B","url":"http://b.test/x","genre":"g"},
                {"id":"station-a-2","name":"C","url":"http://c.test/x","genre":"g"}]"#,
        )
        .unwrap();

        let repo = JsonStationRepository::open(&path).unwrap();
        let ids: Vec<String> = repo.list().iter().map(|s| s.id.to_string()).collect();
        assert_eq!(ids, ["station-a", "station-a-3", "station-a-2"]);
        for station in repo.list() {
            assert_eq!(repo.get(&station.id).unwrap().name, station.name);
        }
    }

    #[test]
    fn open_trims_padded_urls() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        fs::write(
            &path,
            r#"{"version":1,"stations":[{"id":"station-a","name":"A","url":" http://a.test/x ","genre":"g"}]}"#,
        )
        .unwrap();

        let repo = JsonStationRepository::open(&path).unwrap();
        assert_eq!(repo.list()[0].url, "http://a.test/x");
    }
}
