pub mod guard;
pub mod itunes;

pub use guard::{
    ImageKind, detect_image, detect_image_owned, extract_ico_png, is_web_page, sniff_image_format,
};
pub use itunes::{
    ARTWORK_SIZE, AlbumArt, AlbumArtCache, DEFAULT_CACHE_SIZE, DEFAULT_COUNTRY, TrackKey,
    parse_response, search_url, storefront, upscale,
};
