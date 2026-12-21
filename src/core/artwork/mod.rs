pub mod guard;
pub mod itunes;

pub use guard::is_web_page;
pub use itunes::{
    ARTWORK_SIZE, AlbumArt, AlbumArtCache, DEFAULT_CACHE_SIZE, DEFAULT_COUNTRY, TrackKey,
    parse_response, search_url, storefront, upscale,
};
