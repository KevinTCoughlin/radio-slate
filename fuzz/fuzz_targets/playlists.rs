#![no_main]

use libfuzzer_sys::fuzz_target;
use radio_slate::infrastructure::import_export;
use radio_slate::infrastructure::playlist::parsers::{
    is_hls, parse, parse_asx, parse_m3u, parse_pls, parse_xspf, sniff_format,
};

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let _ = is_hls(&text);
    let format = sniff_format(&text);
    let _ = parse(&text, format);
    let _ = parse_pls(&text);
    let _ = parse_m3u(&text);
    let _ = parse_xspf(&text);
    let _ = parse_asx(&text);
    let _ = import_export::parse_pls(&text);
    let _ = import_export::parse_m3u(&text);
});
