//! Playlist station URLs (`.pls`, `.m3u`, `.xspf`, `.asx`) read at play time.
//!
//! A station whose URL is a playlist names its streams inside the playlist.
//! Before playing, the playlist is fetched and its entries become the stream
//! URLs the player tries in order (see
//! [`crate::application::StreamCandidates`]). The rules are shared with the
//! other ShoutKit clients: shoutkit-android#383, shoutkit#327,
//! smodr-winui3#58 and shoutkit-browser-extension#287/#289.
//!
//! - [`parsers`]: the four body formats, read in linear time.
//! - [`entries`]: which entries may be played (http(s), a host, no
//!   credentials; relative entries against the URL after redirects).
//! - [`resolver`]: nested playlists, at most [`resolver::MAX_NESTING`] deep,
//!   [`resolver::MAX_ENTRIES`] entries and [`resolver::TIMEOUT`] in all.
//!
//! The requests themselves are a [`PlaylistSource`], capped at
//! [`entries::MAX_BYTES`]; the app's is in the infrastructure layer.

pub mod entries;
pub mod parsers;
pub mod resolver;

pub use entries::{PlaylistEntries, StreamUrlKind};
pub use parsers::PlaylistFormat;
pub use resolver::{
    PlaylistFailure, PlaylistResolution, PlaylistResolver, PlaylistResponse, PlaylistSource,
    StreamResolver,
};
