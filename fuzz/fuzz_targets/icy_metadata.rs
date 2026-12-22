#![no_main]

use libfuzzer_sys::fuzz_target;
use shoutkit_core::metadata::{is_likely_song_title, parse_track};

fuzz_target!(|data: &[u8]| {
    let raw = String::from_utf8_lossy(data);
    let info = parse_track(&raw);
    let _ = is_likely_song_title(&info, "KEXP");
    let _ = is_likely_song_title(&info, &raw);
});
