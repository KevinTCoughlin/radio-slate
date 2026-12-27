use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::station_entries::{SkippedEntry, json_entry_label, skipped_lines, station_from_json};
#[cfg(test)]
use super::storage::temporary_sibling;
use super::storage::{APP_DIR, atomic_write, config_root, move_aside};
use crate::config::DEFAULT_STATION_URL;
use crate::domain::{Station, StationId, StationRepository};

const DEFAULT_STATION_NAME: &str = "KEXP";
const DEFAULT_STATION_GENRE: &str = "eclectic";
const STORE_VERSION: u32 = 1;

/// The envelope as read: each station entry is kept as raw JSON until it
/// is checked on its own, so one bad entry cannot fail the whole file.
#[derive(Deserialize)]
struct StoreData {
    version: u64,
    stations: Vec<Box<RawValue>>,
}

/// The envelope as written: the loaded stations, then the skipped entries
/// byte for byte.
#[derive(Serialize)]
struct StoreDataOut<'a> {
    version: u32,
    stations: Vec<StoredEntry<'a>>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum StoredEntry<'a> {
    Station(&'a Station),
    Kept(&'a RawValue),
}

/// A station entry in the library file that could not be loaded, for
/// example one saved before a URL check it fails was added.
///
/// It is not listed or playable, but [`JsonStationRepository::save`] writes
/// it back unchanged, after the loaded stations, so the user can fix or
/// remove it by hand.
#[derive(Debug, Clone)]
pub struct SkippedStation {
    /// Which entry it is and why it was skipped.
    pub skipped: SkippedEntry,
    raw: Box<RawValue>,
}

impl SkippedStation {
    /// The entry's JSON exactly as it was read from the file.
    pub fn raw_json(&self) -> &str {
        self.raw.get()
    }
}

/// Just the envelope's `version`, so a store from a newer release is
/// recognised even when its stations no longer parse as [`Station`].
#[derive(Deserialize)]
struct StoreVersion {
    version: u64,
}

/// A durable station repository that persists to a JSON file on disk.
///
/// On first creation (no file present) the KEXP stream is seeded as a
/// built-in fallback so the app is usable out of the box.  A `version`
/// field in the envelope allows forward-compatible migrations.
/// [`save`](Self::save) replaces the file atomically so a crash cannot
/// truncate it.
pub struct JsonStationRepository {
    path: PathBuf,
    stations: Vec<Station>,
    skipped: Vec<SkippedStation>,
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
    /// * If the file is corrupt (invalid UTF-8, or neither the versioned
    ///   envelope nor the legacy array), it is renamed to `<path>.bak`, or
    ///   to a timestamped `<path>.<millis>.bak` when that name is already
    ///   taken, and this returns an error naming the backup. The bytes stay
    ///   on disk, and the next open finds no store and seeds KEXP, so a torn
    ///   write cannot wedge startup forever. An object with an unsupported
    ///   `version` is intact data and is left in place, whatever its
    ///   stations look like. A leading byte order mark is ignored. A
    ///   leftover temp file from [`save`] is not read.
    /// * A station entry that does not load (a missing or mistyped field, or
    ///   a value [`Station::validate`] rejects, such as a URL saved before a
    ///   newer check) is skipped, and the rest of the library opens. Skipped
    ///   entries are listed by [`skipped`](Self::skipped) and described by
    ///   [`skipped_warning`](Self::skipped_warning), and [`save`] keeps them
    ///   in the file. A library whose entries are all skipped opens empty.
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let (mut stations, skipped) = match fs::read(&path) {
            Ok(bytes) => load_entries(entries_from_store_bytes(&path, bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (seed_default_station()?, Vec::new())
            }
            Err(error) => return Err(error.into()),
        };
        drop_copies(&mut stations);
        rekey_duplicate_ids(&mut stations);

        Ok(Self {
            path,
            stations,
            skipped,
        })
    }

    /// The entries of the library file that [`open`](Self::open) could not
    /// load. They are kept in the file on every [`save`](Self::save).
    pub fn skipped(&self) -> &[SkippedStation] {
        &self.skipped
    }

    /// A warning naming each skipped entry and why it was skipped, or
    /// `None` if every entry loaded. Callers print it, so a library that
    /// opens with fewer stations than the file holds says why.
    pub fn skipped_warning(&self) -> Option<String> {
        if self.skipped.is_empty() {
            return None;
        }
        let count = self.skipped.len();
        let noun = if count == 1 { "entry" } else { "entries" };
        Some(format!(
            "skipped {count} station {noun} in '{}' that could not be loaded. \
             Skipped entries stay in the file, after the other stations once it is \
             next saved; fix or remove them there by hand:{}",
            self.path.display(),
            skipped_lines(self.skipped.iter().map(|kept| &kept.skipped)),
        ))
    }

    /// Return the platform-appropriate default path for the station store:
    /// An absolute `$XDG_CONFIG_HOME` overrides the platform default:
    /// `~/.config` on Linux, `~/Library/Application Support` on macOS,
    /// or `%APPDATA%` on Windows. Empty or relative overrides are ignored.
    pub fn default_path() -> anyhow::Result<PathBuf> {
        Ok(config_root()?.join(APP_DIR).join("stations.json"))
    }

    /// Persist the current state to disk, creating parent directories as needed.
    /// Entries [`open`](Self::open) skipped are written after the stations,
    /// exactly as they were read, so a save never drops them.
    ///
    /// The replacement is atomic: the bytes go to a temp file in the same
    /// directory, that file is `sync_all`ed, then it is renamed over the
    /// target. On Unix the directory is fsynced afterwards so the rename
    /// itself survives a crash. A crash before the rename leaves the previous
    /// file untouched; [`open`] ignores the leftover temp file.
    pub fn save(&self) -> anyhow::Result<()> {
        let data = StoreDataOut {
            version: STORE_VERSION,
            stations: self
                .stations
                .iter()
                .map(StoredEntry::Station)
                .chain(self.skipped.iter().map(|kept| StoredEntry::Kept(&kept.raw)))
                .collect(),
        };
        let content = serde_json::to_string_pretty(&data)?;
        atomic_write(&self.path, content.as_bytes())
    }

    /// Add a station to the repository and persist immediately.
    ///
    /// If another stream already uses the station's id, the station gets
    /// the first free `-2`, `-3`, … suffix (see [`place_station`]).
    /// Returns the id it was stored under, or an error if the library
    /// already holds this stream under the same id or a suffixed one.
    pub fn add(&mut self, station: Station) -> anyhow::Result<StationId> {
        self.insert(self.stations.len(), station)
    }

    /// Like [`Self::add`], at `index` instead of the end. An index past the
    /// end means the end.
    ///
    /// # Errors
    ///
    /// Fails as [`Self::add`] does.
    pub fn insert(&mut self, index: usize, station: Station) -> anyhow::Result<StationId> {
        let original_id = station.id.clone();
        let Some(station) = place_station(&self.stations, station) else {
            anyhow::bail!(
                "station '{}' already exists in the library",
                original_id.as_ref()
            );
        };
        let id = station.id.clone();
        self.stations
            .insert(index.min(self.stations.len()), station);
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
        if stations.is_empty() {
            return Ok(0);
        }
        let mut index = StationIndex::from_existing(&self.stations);
        let mut added = 0usize;
        self.stations.reserve(stations.len());
        for station in stations {
            if let Some(placed) = index.place(station) {
                self.stations.push(placed);
                added += 1;
            }
        }
        if added > 0 {
            self.save()?;
        }
        Ok(added)
    }
}

/// Linear-time index over existing station IDs and URLs so bulk imports and
/// startup deduplication stay $O(N + M)$ even with thousands of colliding names.
struct StationIndex {
    taken_ids: HashSet<String>,
    next_suffix: HashMap<String, u32>,
    ids_by_url: HashMap<String, Vec<StationId>>,
}

impl StationIndex {
    fn from_existing(existing: &[Station]) -> Self {
        let mut index = Self {
            taken_ids: HashSet::with_capacity(existing.len()),
            next_suffix: HashMap::new(),
            ids_by_url: HashMap::with_capacity(existing.len()),
        };
        for station in existing {
            index.record(&station.url, &station.id);
        }
        index
    }

    fn record(&mut self, url: &str, id: &StationId) {
        self.taken_ids.insert(id.as_ref().to_owned());
        self.ids_by_url
            .entry(url.to_owned())
            .or_default()
            .push(id.clone());
    }

    fn has_url_in_family(&self, url: &str, base: &str) -> bool {
        self.ids_by_url
            .get(url)
            .is_some_and(|ids| ids.iter().any(|id| in_family(base, id.as_ref())))
    }

    fn allocate_free_id(&mut self, base: &str) -> StationId {
        if !self.taken_ids.contains(base) {
            return StationId::new(base);
        }
        let next = self.next_suffix.entry(base.to_owned()).or_insert(2);
        loop {
            let candidate = format!("{base}-{next}");
            *next += 1;
            if !self.taken_ids.contains(&candidate) {
                return StationId::new(candidate);
            }
        }
    }

    fn place(&mut self, mut station: Station) -> Option<Station> {
        let base = station.id.as_ref().to_owned();
        if self.has_url_in_family(&station.url, &base) {
            return None;
        }
        station.id = self.allocate_free_id(&base);
        self.record(&station.url, &station.id);
        Some(station)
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
    if existing
        .iter()
        .any(|s| s.url == station.url && in_family(&base, s.id.as_ref()))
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

/// Whether `id` is `base` or a suffixed form of it (`<base>-2`, `<base>-3`, …).
fn in_family(base: &str, id: &str) -> bool {
    id == base
        || id
            .strip_prefix(base)
            .and_then(|rest| rest.strip_prefix('-'))
            .filter(|n| !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| n >= 2)
}

/// Drop every later copy of a stream that [`place_station`] would have
/// refused: the same URL under an id in the family of the id its name
/// gives. Older releases kept such copies, and
/// [`open`](JsonStationRepository::open) then gave each its own `-N` id,
/// which a save wrote back. The same stream under another name stays, as
/// `add` allows it.
fn drop_copies(stations: &mut Vec<Station>) {
    let mut ids_by_url: HashMap<String, Vec<StationId>> = HashMap::with_capacity(stations.len());
    let mut kept: Vec<Station> = Vec::with_capacity(stations.len());
    for station in stations.drain(..) {
        let base = StationId::for_name(&station.name);
        let copy = ids_by_url.get(&station.url).is_some_and(|earlier| {
            earlier
                .iter()
                .any(|id| in_family(base.as_ref(), id.as_ref()))
        });
        if !copy {
            ids_by_url
                .entry(station.url.clone())
                .or_default()
                .push(station.id.clone());
            kept.push(station);
        }
    }
    *stations = kept;
}

/// Give every station after the first that shares an id a free suffixed id,
/// so each one can be selected. Unique ids, and the first holder of a
/// shared id, are left as they are.
fn rekey_duplicate_ids(stations: &mut [Station]) {
    let mut taken: HashSet<String> = stations.iter().map(|s| s.id.to_string()).collect();
    let mut seen: HashSet<String> = HashSet::with_capacity(stations.len());
    let mut next_suffix: HashMap<String, u32> = HashMap::new();
    for station in stations.iter_mut() {
        if seen.insert(station.id.to_string()) {
            continue;
        }
        let base = station.id.as_ref().to_owned();
        let next = next_suffix.entry(base.clone()).or_insert(2);
        let id = loop {
            let candidate = format!("{base}-{next}");
            *next += 1;
            if !taken.contains(&candidate) {
                break StationId::new(candidate);
            }
        };
        taken.insert(id.to_string());
        seen.insert(id.to_string());
        station.id = id;
    }
}

fn seed_default_station() -> anyhow::Result<Vec<Station>> {
    let kexp = Station::new(
        DEFAULT_STATION_NAME,
        DEFAULT_STATION_URL,
        DEFAULT_STATION_GENRE,
    )
    .map_err(|e| anyhow::anyhow!(e))?;
    Ok(vec![kexp])
}

/// Check each raw entry on its own: the ones that load become stations, the
/// rest are kept, with the reason, to be reported and saved back.
fn load_entries(entries: Vec<Box<RawValue>>) -> (Vec<Station>, Vec<SkippedStation>) {
    let mut stations = Vec::with_capacity(entries.len());
    let mut skipped = Vec::new();
    for (index, raw) in entries.into_iter().enumerate() {
        // Fast path: deserialize directly into `Station` without materializing a
        // `serde_json::Value` DOM. Fall back to `station_from_json` on failure so
        // skipped-entry labels and error messages stay identical.
        if let Ok(mut station) = serde_json::from_str::<Station>(raw.get()) {
            station.normalize();
            if station.validate().is_ok() {
                stations.push(station);
                continue;
            }
        }
        let loaded = match serde_json::from_str(raw.get()) {
            Ok(value) => station_from_json(index, value),
            // RawValue checks syntax only; a number out of f64 range fails here.
            Err(error) => Err(SkippedEntry::new(
                json_entry_label(index, &serde_json::Value::Null),
                error.to_string(),
            )),
        };
        match loaded {
            Ok(station) => stations.push(station),
            Err(reason) => skipped.push(SkippedStation {
                skipped: reason,
                raw,
            }),
        }
    }
    (stations, skipped)
}

/// Parse store bytes into raw station entries. A corrupt file is renamed
/// aside and reported; an unsupported version is left where it is.
fn entries_from_store_bytes(path: &Path, bytes: Vec<u8>) -> anyhow::Result<Vec<Box<RawValue>>> {
    let Ok(content) = String::from_utf8(bytes) else {
        return bail_corrupt(path);
    };
    // A file saved by an editor that adds a byte order mark is still the
    // user's library, as it is for JSON imports.
    let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
    // Happy path: parse the versioned envelope in a single pass.
    if let Ok(data) = serde_json::from_str::<StoreData>(content) {
        if data.version != u64::from(STORE_VERSION) {
            anyhow::bail!(
                "station store at '{}' uses unsupported version {}",
                path.display(),
                data.version
            );
        }
        return Ok(data.stations);
    }
    // A newer release may store stations in a different shape; check `version`
    // before quarantining so intact newer data is left in place.
    if let Ok(probe) = serde_json::from_str::<StoreVersion>(content)
        && probe.version != u64::from(STORE_VERSION)
    {
        anyhow::bail!(
            "station store at '{}' uses unsupported version {}",
            path.display(),
            probe.version
        );
    }
    // Legacy plain-array format (v0 → v1 migration).
    if let Ok(legacy) = serde_json::from_str::<Vec<Box<RawValue>>>(content) {
        return Ok(legacy);
    }
    bail_corrupt(path)
}

/// Move `path` to `<path>.bak` (or a timestamped `.bak`) and return the error
/// `open` should surface. Fail-closed matches the CLI, which prints open
/// errors and exits; the backup means the next launch can seed a fresh store.
fn bail_corrupt<T>(path: &Path) -> anyhow::Result<T> {
    let backup = move_aside(path)?;
    anyhow::bail!(
        "station store at '{}' is corrupt and was moved aside to '{}'; starting again creates a fresh library",
        path.display(),
        backup.display()
    );
}

impl StationRepository for JsonStationRepository {
    fn list(&self) -> Vec<Station> {
        self.stations.clone()
    }

    fn get(&self, id: &StationId) -> Option<Station> {
        self.stations.iter().find(|s| s.id == *id).cloned()
    }

    fn len(&self) -> usize {
        self.stations.len()
    }

    fn first(&self) -> Option<Station> {
        self.stations.first().cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// The library is the user's data: any sequence of edits must leave
    /// every station selectable by a unique id, and what is saved must
    /// reopen exactly as it was. Any bytes in the store file must open to
    /// valid stations or a reported error, never a panic.
    mod properties {
        use super::*;
        use proptest::prelude::*;

        fn config() -> ProptestConfig {
            // Every edit fsyncs, so CI runs 64 cases (a few seconds).
            // PROPTEST_CASES=5000 cargo test searches longer.
            let cases = std::env::var("PROPTEST_CASES")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(64);
            ProptestConfig {
                cases,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }

        /// Few names and hosts, so ids and URLs collide often: that is where
        /// suffixing and duplicate detection have to work. Names include ones
        /// that already look suffixed ("a 2" becomes `station-a-2`).
        fn station() -> impl Strategy<Value = Station> {
            (
                prop::sample::select(vec!["a", "a 2", "a-2", "b", "B", " a ", "ü", "a 2 2"]),
                prop::sample::select(vec!["one", "two", "three"]),
                prop::sample::select(vec!["http", "https", "HTTP"]),
            )
                .prop_map(|(name, host, scheme)| {
                    Station::new(name, &format!("{scheme}://{host}.test/live"), "jazz")
                        .expect("generated station should validate")
                })
        }

        #[derive(Debug, Clone)]
        enum Op {
            Add(Station),
            AddMany(Vec<Station>),
            RemoveAt(usize),
            Reopen,
        }

        fn op() -> impl Strategy<Value = Op> {
            prop_oneof![
                4 => station().prop_map(Op::Add),
                2 => prop::collection::vec(station(), 0..5).prop_map(Op::AddMany),
                2 => any::<usize>().prop_map(Op::RemoveAt),
                1 => Just(Op::Reopen),
            ]
        }

        /// Entries a library may hold that do not load: URLs earlier
        /// releases accepted, missing or mistyped fields, and non-objects.
        const BAD_ENTRIES: [&str; 6] = [
            r#"{"id":"station-ws","name":"WS","url":"http:// /live","genre":"g"}"#,
            r#"{"id":"station-nohost","name":"No Host","url":"http:///x","genre":"g"}"#,
            r#"{"id":"station-ftp","name":"FTP","url":"ftp://a.test/x","genre":"g"}"#,
            r#"{"id":"station-a","name":"A","url":"http://a.test/x"}"#,
            r#"{"id":"station-n","name":7,"url":"http://n.test/x","genre":"g"}"#,
            r#"[1, 2]"#,
        ];

        fn assert_ids_unique(stations: &[Station]) -> Result<(), TestCaseError> {
            let mut seen = HashSet::new();
            for station in stations {
                prop_assert!(
                    seen.insert(station.id.clone()),
                    "duplicate id {}",
                    station.id
                );
            }
            Ok(())
        }

        proptest! {
            #![proptest_config(config())]

            #[test]
            fn edits_keep_ids_unique_and_survive_reopen(ops in prop::collection::vec(op(), 0..24)) {
                let dir = TempDir::new().unwrap();
                let path = tmp_path(&dir);
                let mut repo = JsonStationRepository::open(&path).unwrap();
                for op in ops {
                    match op {
                        Op::Add(station) => {
                            let before = repo.list();
                            match repo.add(station.clone()) {
                                Ok(id) => {
                                    let stored = repo.get(&id).unwrap();
                                    prop_assert_eq!(&stored.url, &station.url);
                                    prop_assert_eq!(repo.list().len(), before.len() + 1);
                                }
                                // Only a stream already stored in this id's
                                // family may be refused.
                                Err(_) => {
                                    prop_assert!(before.iter().any(|s| s.url == station.url));
                                    prop_assert_eq!(repo.list(), before);
                                }
                            }
                        }
                        Op::AddMany(stations) => {
                            let before = repo.list().len();
                            let added = repo.add_many(stations).unwrap();
                            prop_assert_eq!(repo.list().len(), before + added);
                        }
                        Op::RemoveAt(index) => {
                            let stations = repo.list();
                            if let Some(victim) = stations.get(index % stations.len().max(1)) {
                                prop_assert!(repo.remove(&victim.id).unwrap());
                                prop_assert!(repo.get(&victim.id).is_none());
                            }
                        }
                        Op::Reopen => {
                            repo.save().unwrap();
                            let reopened = JsonStationRepository::open(&path).unwrap();
                            prop_assert_eq!(reopened.list(), repo.list());
                            repo = reopened;
                        }
                    }
                    assert_ids_unique(&repo.list())?;
                    for station in repo.list() {
                        prop_assert!(station.validate().is_ok(), "{station:?}");
                    }
                }
                repo.save().unwrap();
                let reopened = JsonStationRepository::open(&path).unwrap();
                prop_assert_eq!(reopened.list(), repo.list());
            }

            /// A library with bad entries anywhere opens with exactly the
            /// good ones, and a save keeps every bad entry byte for byte.
            #[test]
            fn bad_entries_are_skipped_and_survive_saves(
                entries in prop::collection::vec(
                    prop_oneof![
                        station().prop_map(|s| (true, serde_json::to_string(&s).unwrap())),
                        prop::sample::select(BAD_ENTRIES.to_vec())
                            .prop_map(|raw| (false, raw.to_string())),
                    ],
                    0..8,
                ),
                legacy in any::<bool>(),
            ) {
                let dir = TempDir::new().unwrap();
                let path = tmp_path(&dir);
                let joined = entries.iter().map(|(_, raw)| raw.as_str()).collect::<Vec<_>>().join(",");
                let body = if legacy {
                    format!("[{joined}]")
                } else {
                    format!("{{\"version\":1,\"stations\":[{joined}]}}")
                };
                fs::write(&path, &body).unwrap();

                let repo = JsonStationRepository::open(&path).unwrap();
                // Every good entry but copies of a stream already listed,
                // which `add` would refuse too.
                let mut distinct: Vec<Station> = Vec::new();
                for (_, raw) in entries.iter().filter(|(ok, _)| *ok) {
                    let station: Station = serde_json::from_str(raw).unwrap();
                    let base = StationId::for_name(&station.name);
                    if !distinct.iter().any(|s| s.url == station.url && in_family(base.as_ref(), s.id.as_ref())) {
                        distinct.push(station);
                    }
                }
                let good = distinct.len();
                let bad: Vec<&str> = entries.iter().filter(|(ok, _)| !*ok).map(|(_, raw)| raw.as_str()).collect();
                prop_assert_eq!(repo.list().len(), good);
                assert_ids_unique(&repo.list())?;
                let kept: Vec<&str> = repo.skipped().iter().map(SkippedStation::raw_json).collect();
                prop_assert_eq!(&kept, &bad);
                // Opening never writes.
                prop_assert_eq!(fs::read_to_string(&path).unwrap(), body);

                repo.save().unwrap();
                let reopened = JsonStationRepository::open(&path).unwrap();
                prop_assert_eq!(reopened.list(), repo.list());
                let kept: Vec<&str> = reopened.skipped().iter().map(SkippedStation::raw_json).collect();
                prop_assert_eq!(&kept, &bad);
            }

            #[test]
            fn any_store_bytes_open_to_valid_stations_or_an_error(
                bytes in prop_oneof![
                    prop::collection::vec(any::<u8>(), 0..300),
                    prop::collection::vec(station(), 0..6).prop_map(|stations| {
                        // A legacy array with duplicate ids and padding.
                        serde_json::to_vec(&stations).unwrap()
                    }),
                    (any::<u32>(), prop::collection::vec(station(), 0..4)).prop_map(|(version, stations)| {
                        serde_json::to_vec(&serde_json::json!({ "version": version % 3, "stations": stations })).unwrap()
                    }),
                ]
            ) {
                let dir = TempDir::new().unwrap();
                let path = tmp_path(&dir);
                fs::write(&path, &bytes).unwrap();
                match JsonStationRepository::open(&path) {
                    Ok(repo) => {
                        assert_ids_unique(&repo.list())?;
                        for station in repo.list() {
                            prop_assert!(station.validate().is_ok(), "{station:?}");
                        }
                        // Opening twice without a save gives the same ids.
                        let again = JsonStationRepository::open(&path).unwrap();
                        prop_assert_eq!(again.list(), repo.list());
                    }
                    Err(_) => {
                        // A corrupt store is moved aside, so the next open
                        // starts a fresh library; anything left in place is
                        // intact data (an unsupported version) that must
                        // keep failing rather than be overwritten.
                        if path.exists() {
                            prop_assert!(JsonStationRepository::open(&path).is_err());
                            prop_assert_eq!(fs::read(&path).unwrap(), bytes);
                        } else {
                            let fresh = JsonStationRepository::open(&path).unwrap();
                            prop_assert_eq!(fresh.list().len(), 1);
                        }
                    }
                }
            }
        }
    }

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

        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(
            names
                .iter()
                .all(|name| !name.to_string_lossy().ends_with(".tmp")),
            "save left a temp file behind: {names:?}"
        );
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
        let body = r#"{"version":2,"stations":[]}"#;
        fs::write(&path, body).unwrap();

        assert!(JsonStationRepository::open(&path).is_err());
        // An unsupported version is intact data, not a torn write.
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        assert!(!dir.path().join("stations.json.bak").exists());
    }

    #[test]
    fn newer_store_with_a_different_station_shape_is_left_in_place() {
        // A later release may drop or rename station fields. An older
        // binary must report the version, not quarantine the library.
        for body in [
            r#"{"version":2,"stations":[{"id":"station-a","name":"A","url":"http://a.test/x"}]}"#,
            r#"{"version":2,"stations":{"station-a":{"url":"http://a.test/x"}}}"#,
            r#"{"stations":[],"version":7,"extra":true}"#,
        ] {
            let dir = TempDir::new().unwrap();
            let path = tmp_path(&dir);
            fs::write(&path, body).unwrap();

            let Err(error) = JsonStationRepository::open(&path) else {
                panic!("a newer store should not open: {body}");
            };
            let message = error.to_string();
            assert!(message.contains("unsupported version"), "{message}");
            assert_eq!(fs::read_to_string(&path).unwrap(), body);
            assert!(!dir.path().join("stations.json.bak").exists());
        }
    }

    #[test]
    fn open_ignores_a_leading_byte_order_mark() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        let body = "\u{feff}{\"version\":1,\"stations\":[{\"id\":\"station-a\",\"name\":\"A\",\"url\":\"http://a.test/x\",\"genre\":\"jazz\"}]}";
        fs::write(&path, body).unwrap();

        let repo = JsonStationRepository::open(&path).unwrap();
        assert_eq!(repo.list().len(), 1);
        assert_eq!(repo.list()[0].name, "A");
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        assert!(!dir.path().join("stations.json.bak").exists());

        // The legacy array is read the same way.
        let legacy = "\u{feff}[{\"id\":\"station-b\",\"name\":\"B\",\"url\":\"http://b.test/x\",\"genre\":\"pop\"}]";
        fs::write(&path, legacy).unwrap();
        let repo = JsonStationRepository::open(&path).unwrap();
        assert_eq!(repo.list()[0].name, "B");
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
    fn open_drops_copies_of_one_stream_saved_by_older_versions() {
        // Older releases saved a second copy of a station as it was, or
        // under the `-2` id `open` gave it; a hand-merged file can hold
        // both. Each is the same stream and showed up twice in the list
        // and in Next Station.
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        let body = r#"{"version":1,"stations":[
            {"id":"station-a","name":"A","url":"http://a.test/x","genre":"g"},
            {"id":"station-a","name":"A","url":"http://a.test/x","genre":"g"},
            {"id":"station-a-2","name":"a","url":"http://a.test/x","genre":"g"},
            {"id":"station-b","name":"B","url":"http://b.test/x","genre":"g"},
            {"id":"station-b-3","name":"B","url":"http://b.test/x","genre":"g"},
            {"id":"station-a-3","name":"A","url":"http://a.test/other","genre":"g"},
            {"id":"station-c","name":"C","url":"http://a.test/x","genre":"g"}]}"#;
        fs::write(&path, body).unwrap();

        let repo = JsonStationRepository::open(&path).unwrap();
        let ids: Vec<String> = repo.list().iter().map(|s| s.id.to_string()).collect();
        // A different stream under a suffixed id stays, and so does the same
        // stream under another name: `add` keeps both of those too.
        assert_eq!(ids, ["station-a", "station-b", "station-a-3", "station-c"]);
        // Opening never writes; the next save drops the copies.
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        repo.save().unwrap();
        let reopened = JsonStationRepository::open(&path).unwrap();
        assert_eq!(reopened.list(), repo.list());
    }

    #[test]
    fn in_family_requires_canonical_numeric_suffixes_so_distinct_names_survive() {
        assert!(in_family("station-a", "station-a"));
        assert!(in_family("station-a", "station-a-2"));
        assert!(in_family("station-a", "station-a-10"));
        assert!(!in_family("station-a", "station-a-1"));
        assert!(!in_family("station-a", "station-a-02"));
        assert!(!in_family("station-a", "station-a-+2"));

        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        let body = r#"{"version":1,"stations":[
            {"id":"station-radio-+2","name":"Radio +2","url":"http://same.test/live","genre":"g"},
            {"id":"station-radio-02","name":"Radio 02","url":"http://same.test/live","genre":"g"},
            {"id":"station-radio","name":"Radio","url":"http://same.test/live","genre":"g"}]}"#;
        fs::write(&path, body).unwrap();

        let repo = JsonStationRepository::open(&path).unwrap();
        let ids: Vec<String> = repo.list().iter().map(|s| s.id.to_string()).collect();
        assert_eq!(
            ids,
            ["station-radio-+2", "station-radio-02", "station-radio"]
        );

        let mut fresh = JsonStationRepository::open(dir.path().join("fresh.json")).unwrap();
        let plus = Station::new("Radio +2", "http://same.test/live", "g").unwrap();
        let zero = Station::new("Radio 02", "http://same.test/live", "g").unwrap();
        let base = Station::new("Radio", "http://same.test/live", "g").unwrap();
        assert_eq!(fresh.add(plus).unwrap().as_ref(), "station-radio-+2");
        assert_eq!(fresh.add(zero).unwrap().as_ref(), "station-radio-02");
        assert_eq!(fresh.add(base).unwrap().as_ref(), "station-radio");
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

    #[test]
    fn leftover_temp_file_does_not_break_open() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        let station = Station::new("Test FM", "https://example.test/stream", "pop").unwrap();
        let mut repo = JsonStationRepository::open(&path).unwrap();
        repo.add(station.clone()).unwrap();

        let leftover = temporary_sibling(&path);
        fs::write(&leftover, "{not a station store").unwrap();

        let reloaded = JsonStationRepository::open(&path).unwrap();
        assert!(reloaded.list().iter().any(|s| s.id == station.id));
        assert_eq!(
            fs::read_to_string(&leftover).unwrap(),
            "{not a station store"
        );

        // A temp left behind before the store file exists is not the store.
        let empty = TempDir::new().unwrap();
        let missing = tmp_path(&empty);
        let orphan = temporary_sibling(&missing);
        fs::write(&orphan, "{not a station store").unwrap();
        let seeded = JsonStationRepository::open(&missing).unwrap();
        assert_eq!(seeded.list().len(), 1);
        assert_eq!(seeded.list()[0].name, DEFAULT_STATION_NAME);
        assert!(!missing.exists());
        assert_eq!(fs::read_to_string(&orphan).unwrap(), "{not a station store");
    }

    #[test]
    fn open_moves_corrupt_store_aside() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        let garbage = "{this is not json";
        fs::write(&path, garbage).unwrap();

        let Err(error) = JsonStationRepository::open(&path) else {
            panic!("corrupt store should not open");
        };
        let message = error.to_string();
        assert!(message.contains("corrupt"), "{message}");
        assert!(!path.exists(), "corrupt store should be moved aside");

        let bak = dir.path().join("stations.json.bak");
        assert_eq!(fs::read_to_string(&bak).unwrap(), garbage);
        assert!(message.contains(bak.to_str().unwrap()), "{message}");

        // The failure is not sticky: the next open seeds a fresh library.
        let recovered = JsonStationRepository::open(&path).unwrap();
        assert_eq!(recovered.list()[0].name, DEFAULT_STATION_NAME);
        assert!(!path.exists());

        // A later corrupt file must not clobber the first backup.
        let later = "truncated";
        fs::write(&path, later).unwrap();
        let Err(error) = JsonStationRepository::open(&path) else {
            panic!("corrupt store should not open");
        };
        assert_eq!(fs::read_to_string(&bak).unwrap(), garbage);
        assert!(!path.exists());
        let stamped: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| {
                name.starts_with("stations.json.")
                    && name.ends_with(".bak")
                    && name != "stations.json.bak"
            })
            .collect();
        assert_eq!(stamped.len(), 1, "{stamped:?}");
        assert_eq!(
            fs::read_to_string(dir.path().join(&stamped[0])).unwrap(),
            later
        );
        assert!(error.to_string().contains(&stamped[0]), "{error}");
    }

    const MIXED_LIBRARY: &str = r#"{"version":1,"stations":[
  {"id":"station-good","name":"Good","url":"http://good.test/live","genre":"jazz"},
  {"id":"station-blank-host","name":"Blank Host","url":"http:// /live","genre":"rock"},
  {"id":"station-other","name":"Other","url":"https://other.test/x","genre":"pop"},
  {"id":"station-half","name":"Half","url":"http://half.test/x"}
]}"#;

    #[test]
    fn open_loads_good_stations_and_skips_bad_ones() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        fs::write(&path, MIXED_LIBRARY).unwrap();

        let repo = JsonStationRepository::open(&path).unwrap();
        let names: Vec<String> = repo.list().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["Good", "Other"]);
        let skipped: Vec<String> = repo
            .skipped()
            .iter()
            .map(|kept| kept.skipped.to_string())
            .collect();
        assert_eq!(
            skipped,
            [
                r#"station 2 "Blank Host" (id "station-blank-host"): station url host must not contain whitespace"#,
                r#"station 4 "Half" (id "station-half"): missing field `genre`"#,
            ]
        );

        let warning = repo.skipped_warning().unwrap();
        assert!(
            warning.starts_with("skipped 2 station entries in '"),
            "{warning}"
        );
        assert!(warning.contains(path.to_str().unwrap()), "{warning}");
        assert!(warning.contains(&skipped[0]), "{warning}");
        assert!(warning.contains(&skipped[1]), "{warning}");

        // Opening reads only; nothing is moved aside or rewritten.
        assert_eq!(fs::read_to_string(&path).unwrap(), MIXED_LIBRARY);
        assert!(!dir.path().join("stations.json.bak").exists());
    }

    #[test]
    fn save_keeps_skipped_entries_in_the_file() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        fs::write(&path, MIXED_LIBRARY).unwrap();

        let mut repo = JsonStationRepository::open(&path).unwrap();
        let raw: Vec<String> = repo
            .skipped()
            .iter()
            .map(|kept| kept.raw_json().to_string())
            .collect();
        assert_eq!(
            raw[0],
            r#"{"id":"station-blank-host","name":"Blank Host","url":"http:// /live","genre":"rock"}"#
        );
        // Every mutation saves; none may drop the skipped entries.
        repo.add(Station::new("New", "http://new.test/x", "g").unwrap())
            .unwrap();
        repo.remove(&StationId::new("station-good")).unwrap();

        let content = fs::read_to_string(&path).unwrap();
        for entry in &raw {
            assert!(
                content.contains(entry.as_str()),
                "{entry} missing from {content}"
            );
        }
        let saved: serde_json::Value = serde_json::from_str(&content).unwrap();
        let ids: Vec<&str> = saved["stations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_str().unwrap())
            .collect();
        // Loaded stations first, then the skipped entries in file order.
        assert_eq!(
            ids,
            [
                "station-other",
                "station-new",
                "station-blank-host",
                "station-half"
            ]
        );

        let reopened = JsonStationRepository::open(&path).unwrap();
        assert_eq!(reopened.list(), repo.list());
        let kept: Vec<&str> = reopened
            .skipped()
            .iter()
            .map(SkippedStation::raw_json)
            .collect();
        assert_eq!(kept, raw);

        // Once fixed by hand, the entry loads like any other.
        fs::write(
            &path,
            content.replace("http:// /live", "http://fixed.test/live"),
        )
        .unwrap();
        let fixed = JsonStationRepository::open(&path).unwrap();
        assert_eq!(fixed.skipped().len(), 1);
        assert!(
            fixed
                .get(&StationId::new("station-blank-host"))
                .is_some_and(|s| s.url == "http://fixed.test/live")
        );
    }

    #[test]
    fn library_of_only_bad_stations_opens_empty() {
        let dir = TempDir::new().unwrap();
        let path = tmp_path(&dir);
        let body = r#"[{"id":"station-a","name":"A","url":"http:// /a","genre":"g"},
            {"id":"station-b","name":"B","url":"http://[::1] /b","genre":"g"}]"#;
        fs::write(&path, body).unwrap();

        let repo = JsonStationRepository::open(&path).unwrap();
        // An existing file is the user's library: no KEXP seed.
        assert!(repo.list().is_empty());
        assert_eq!(repo.skipped().len(), 2);
        assert!(repo.skipped_warning().is_some());
        assert_eq!(fs::read_to_string(&path).unwrap(), body);

        // The legacy array is migrated to the envelope with both entries.
        repo.save().unwrap();
        let reopened = JsonStationRepository::open(&path).unwrap();
        assert!(reopened.list().is_empty());
        assert_eq!(reopened.skipped().len(), 2);
        assert!(fs::read_to_string(&path).unwrap().starts_with("{"));
    }

    #[test]
    fn library_without_bad_stations_has_no_warning() {
        let dir = TempDir::new().unwrap();
        let repo = JsonStationRepository::open(tmp_path(&dir)).unwrap();
        assert!(repo.skipped().is_empty());
        assert!(repo.skipped_warning().is_none());
    }
}
