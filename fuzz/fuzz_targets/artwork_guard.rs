#![no_main]

use libfuzzer_sys::fuzz_target;
use shoutkit_core::artwork::{detect_image, extract_ico_png, is_web_page, parse_response, sniff_image_format};

fuzz_target!(|data: &[u8]| {
    let _ = is_web_page(None, data);
    let _ = is_web_page(Some("text/html; charset=utf-8"), data);
    let _ = is_web_page(Some("image/png"), data);
    let _ = sniff_image_format(data);
    let _ = extract_ico_png(data);
    let _ = detect_image(data);
    let _ = parse_response(data);
});
