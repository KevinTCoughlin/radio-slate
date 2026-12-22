#![no_main]

use libfuzzer_sys::fuzz_target;
use radio_slate::infrastructure::audio_player::observe_playback_output;

fuzz_target!(|data: &[u8]| {
    let url = "https://radio.example/live.mp3";
    let _ = observe_playback_output(url, true, data);
    let _ = observe_playback_output(url, false, data);
});
