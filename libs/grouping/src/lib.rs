//! How Spiral groups a library's tracks into albums and artists.
//!
//! This crate is the one implementation of the grouping rules. The desktop
//! host, the iOS client (through `libs/ffi`) and any later host link it, so
//! every app shows the same albums and artists for the same tracks. Grouping
//! is computed on read from track tags: no app stores album or artist tables.
//!
//! # Keys
//!
//! Every key part is a tag value passed through [`normalize_name`] (control
//! characters and runs of whitespace become one space, the ends are trimmed,
//! the text is NFC), or [`UNKNOWN`] when the tag is missing or blank.
//!
//! - [`album_key`]: the album title and the album artist (the track's album
//!   artist, else its artist), joined by [`ALBUM_KEY_SEPARATOR`].
//! - [`album_artist_key`]: the artist in discography mode. It is the second
//!   part of the album key, so an album belongs to exactly one discography
//!   artist. It is not split on `;`.
//! - [`performer_keys`]: the artists in performers mode, from the track's
//!   artist split on `;` ([`split_artist_field`]), duplicates removed. A track
//!   with no performer names falls back to its album-artist key.
//!
//! [`UNKNOWN`] is a fixed, locale-free placeholder that no tag value can
//! normalize to. Test a key part with [`is_unknown`] and show the translated
//! "Unknown Album" or "Unknown Artist" text in its place; never put
//! translated text in a key.
//!
//! # Order and picks
//!
//! [`compare_album_order`] orders an album's tracks: disc (missing is disc 1),
//! then track number (missing last), then title by Unicode code point. The
//! code-point step only makes the order total. Locale collation stays per
//! platform: to show an album, re-sort each run of tracks with the same disc
//! and track number by the platform's localized title comparison. Album and
//! artist lists come back sorted by key; sort them for display the same way.
//!
//! [`group_albums`] picks each album's year (the first year in album order).
//! [`pick_album_front`] picks its front image from the tracks' art links.
//!
//! # Rules version
//!
//! [`RULES_VERSION`] changes whenever any rule here changes a key, a group, an
//! order or a pick. Artist keys are also the owners of `artist_artwork` rows
//! in the sync protocol, so a rule change is a protocol change: hosts and
//! clients must agree on the version, and a host that moves to a new version
//! must re-key the artist artwork it stores.
//!
//! # Spec
//!
//! `tests/spec.json` holds the rules as cases (input tracks, expected keys
//! and groups). The Rust tests run it; every binding of this crate should run
//! the same file.

mod albums;
mod art;
mod artists;
mod names;

pub use albums::{
    album_key, album_title_key, compare_album_order, group_albums, Album, ALBUM_KEY_SEPARATOR,
};
pub use art::{pick_album_front, ArtRef, FRONT_KIND};
pub use artists::{album_artist_key, group_artists, performer_keys, Artist, ArtistMode};
pub use names::{is_unknown, normalize_name, split_artist_field, UNKNOWN};

/// Bumped whenever a rule changes any output. See the crate docs.
pub const RULES_VERSION: u32 = 1;

/// The tags grouping reads from a track. Implement it on whatever row type an
/// app already has; nothing here copies the track.
pub trait GroupTrack {
    fn title(&self) -> &str;
    fn artist(&self) -> Option<&str>;
    fn album(&self) -> Option<&str>;
    fn album_artist(&self) -> Option<&str>;
    fn disc_number(&self) -> Option<i64>;
    fn track_number(&self) -> Option<i64>;
    fn year(&self) -> Option<i64>;
}
