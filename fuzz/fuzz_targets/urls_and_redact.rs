#![no_main]

use libfuzzer_sys::fuzz_target;
use radio_slate::domain::station::sanitize_favicon_url;
use radio_slate::domain::{Station, station_name_from_url};
use radio_slate::infrastructure::redact_url;
use shoutkit_core::artwork::search_url;
use shoutkit_core::directory::sanitize_http_url;

fuzz_target!(|data: &[u8]| {
    let input = String::from_utf8_lossy(data);

    let once = redact_url(&input);
    let twice = redact_url(&once);
    assert_eq!(once, twice, "redact_url must be idempotent");

    let _ = sanitize_favicon_url(&input);
    let _ = sanitize_http_url(&input);
    let _ = station_name_from_url(&input);
    let _ = search_url(&input, &once, Some(&input));

    if let Ok(station) = Station::new("Fuzz FM", &input, "eclectic") {
        assert!(station.validate().is_ok());
        assert!(!station.url.chars().any(char::is_control));
    }
});
