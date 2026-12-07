//! Spiral's shared Rust for thin clients, through UniFFI.
//!
//! A client (the iOS app now, Android later) links this crate as
//! `spiral_core`. It wraps two crates and adds no rules of its own:
//!
//! - [`Replica`]: the client's copy of a host's catalog
//!   (`spiral_sync::replica`). The client fetches sync responses over its own
//!   transport (it owns the pinned TLS) and hands the bytes here.
//! - Reads for the UI: tracks, playlists, albums and artists, grouped on read
//!   by `spiral-grouping`. Nothing grouped is stored and no client keeps its
//!   own copy of a grouping rule.
//!
//! Everything here is platform-neutral: plain records, enums, one object and
//! one callback interface. Errors come back as [`SpiralError`]; nothing
//! panics across the boundary on bad input.

mod library;
mod replica;

pub use library::{AlbumInfo, ArtistInfo, ArtistMode, PlaylistInfo, TrackInfo};
pub use replica::{
    ChangesOutcome, HostState, Replica, ReplicaObserver, ReplicaUpdate, SnapshotReason, SyncAction,
    SyncCursor, SyncEntity,
};

uniffi::setup_scaffolding!("spiral_core");

/// Why a call failed.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum SpiralError {
    /// SQLite failed to open, read or write the replica file.
    #[error("replica database: {message}")]
    Database { message: String },
    /// The bytes aren't the sync response the call expects.
    #[error("sync response: {message}")]
    InvalidResponse { message: String },
    /// A change set whose `rev` is below its `since`. Nothing was written.
    #[error("change set goes back from rev {since} to rev {rev}")]
    BackwardsChangeSet { since: u64, rev: u64 },
    /// A rev too large for the replica to store. Nothing was written.
    #[error("rev {rev} is too large to store")]
    RevOutOfRange { rev: u64 },
    /// A later version of the app wrote the replica file.
    #[error("replica schema version {version} is newer than this app's")]
    UnsupportedSchema { version: i64 },
    /// SQLite wouldn't put the replica in WAL mode.
    #[error("replica database is in {mode} journal mode, not WAL")]
    NotWal { mode: String },
    /// Changes that don't continue the replica's cursor. `apply_changes_json`
    /// reports this as [`ChangesOutcome::NeedsSnapshot`] instead; it is here
    /// so every replica error has a variant.
    #[error("{message}")]
    CursorMismatch { message: String },
}

impl From<spiral_sync::replica::ReplicaError> for SpiralError {
    fn from(e: spiral_sync::replica::ReplicaError) -> Self {
        use spiral_sync::replica::ReplicaError as E;
        match e {
            E::Sqlite(e) => SpiralError::Database {
                message: e.to_string(),
            },
            E::Json(e) => SpiralError::InvalidResponse {
                message: e.to_string(),
            },
            E::BackwardsChangeSet { since, rev } => SpiralError::BackwardsChangeSet {
                since: since.0,
                rev: rev.0,
            },
            E::RevOutOfRange(rev) => SpiralError::RevOutOfRange { rev: rev.0 },
            E::UnsupportedSchema { version } => SpiralError::UnsupportedSchema { version },
            E::NotWal { mode } => SpiralError::NotWal { mode },
            e @ E::CursorMismatch { .. } => SpiralError::CursorMismatch {
                message: e.to_string(),
            },
        }
    }
}

/// The key part grouping uses for a missing or blank album or artist tag.
/// Show translated "Unknown Album" / "Unknown Artist" text in its place.
#[uniffi::export]
pub fn unknown_key_part() -> String {
    spiral_grouping::UNKNOWN.to_owned()
}

/// Whether a key part (an album title key or an artist key) is the unknown
/// placeholder.
#[uniffi::export]
pub fn is_unknown(part: String) -> bool {
    spiral_grouping::is_unknown(&part)
}

/// The grouping rules version the keys here are made with. Hosts and clients
/// must agree on it.
#[uniffi::export]
pub fn grouping_rules_version() -> u32 {
    spiral_grouping::RULES_VERSION
}
