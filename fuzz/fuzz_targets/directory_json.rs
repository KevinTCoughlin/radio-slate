#![no_main]

use libfuzzer_sys::fuzz_target;
use shoutkit_core::directory::parse_radio_browser_stations;

fuzz_target!(|data: &[u8]| {
    if let Ok(stations) = parse_radio_browser_stations(data, 50) {
        assert!(stations.len() <= 50);
        for station in stations {
            assert!(!station.name.trim().is_empty());
            assert!(!station.name.chars().any(char::is_control));
        }
    }
});
