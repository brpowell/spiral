//! Spiral's shared Rust for thin clients, through UniFFI.
//!
//! A client (the iOS app now, Android later) links this crate as
//! `spiral_core`. It wraps two crates and adds no rules of its own:
//!
//! - [`Replica`]: the client's copy of a host's catalog
//!   (`spiral_sync::replica`). The client fetches sync responses over its own
//!   transport (it owns the pinned TLS) and hands the bytes here.
//! - Offline download bookkeeping on the same [`Replica`]: the queue, the
//!   removals, the files held, the plan outbox and held reports. The app
//!   downloads and deletes files; Rust decides which and keeps the books.
//! - The listening history on the same [`Replica`]: plays recorded here and
//!   waiting to be sent, the host's history, and the play counts and scores
//!   they give, by `spiral-listening`'s rules.
//! - [`CustomizationCache`]: what the host says to show (themes,
//!   visualizers) and the files it needs, verified by hash and kept for the
//!   next launch. The app downloads; Rust checks and keeps what arrives.
//!   Its `appearance()` is the theme to show: the host's, checked, with its
//!   palette derived by `spiral-appearance`, or the built-in Sprig Dark.
//! - [`AudioFrameTimeline`]: visualizer audio frames from the app's audio
//!   tap, analysed by `spiral-analyser` and keyed by item time.
//! - Reads for the UI: tracks, playlists, albums and artists, grouped on read
//!   by `spiral-grouping`. Nothing grouped is stored and no client keeps its
//!   own copy of a grouping rule.
//!
//! Everything here is platform-neutral: plain records, enums, a few objects
//! and one callback interface. Errors come back as [`SpiralError`]; nothing
//! panics across the boundary on bad input.

mod audio;
mod customization;
mod downloads;
mod library;
mod listens;
mod replica;
mod theme;
mod visualizer;

pub use audio::{analyser_frame_bytes, AudioFrameTimeline};
pub use customization::{
    capabilities_json, CachedFile, CachedSlot, CustomizationCache, CustomizationState,
    DeviceCapabilities, FileDownload, WantedFile, MAX_CACHE_BYTES,
};
pub use downloads::{
    group_download_status, DownloadPlanEdit, DownloadPlanInfo, DownloadStatus, GroupCoverage,
    GroupDownload, HeldFile, HeldReportOutcome, HeldReportRequest, HeldSummary, PendingRemoval,
    PlanPatchRequest, QueuedDownload, RemovalReason, SwitchOnPreview,
};
pub use library::{AlbumInfo, ArtistInfo, ArtistMode, PlaylistInfo, TrackInfo};
pub use listens::{
    ListenEnd, ListensOutcome, ListensPlace, ListensUploadRequest, LocalListen, PlayStats,
};
pub use replica::{
    ChangesOutcome, HostState, Replica, ReplicaObserver, ReplicaUpdate, SnapshotReason, SyncAction,
    SyncCursor, SyncEntity,
};
pub use theme::{
    builtin_theme, customization_status_json, theme_font_ids, AppTheme, Rgba, SlotReport,
    SlotReportState, ThemeAppearance, ThemePalette,
};

pub use visualizer::{visualizer_layers, VizLayer, VizLayerKind};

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
    /// A downloaded file's size isn't the catalog's. Nothing was recorded:
    /// delete the file and download it again.
    #[error("download of track {track_id} is {actual} bytes, the catalog says {expected}")]
    SizeMismatch {
        track_id: String,
        expected: u64,
        actual: u64,
    },
    /// A download for a track deleted from the library meanwhile. Nothing was
    /// recorded: delete the file.
    #[error("track {track_id} is not in the catalog")]
    NotInCatalog { track_id: String },
    /// The host asked for an inventory in answer to an inventory. Nothing was
    /// recorded; don't resend it in a loop.
    #[error("the host asked for an inventory in answer to an inventory")]
    InventoryRefused,
    /// A customization file the latest response doesn't name, or a malformed
    /// hash. Nothing was started.
    #[error("no customization slot names file {sha256}")]
    FileNotWanted { sha256: String },
    /// A customization download that isn't the file its slot declared: too
    /// large, short, or with another hash. It was deleted.
    #[error("customization file {sha256} refused: {reason}")]
    FileRejected { sha256: String, reason: String },
    /// The customization cache has no room for the file. Nothing was started.
    #[error("the customization cache is full")]
    CacheFull,
    /// The customization cache's folder couldn't be read or written.
    #[error("customization cache: {message}")]
    Storage { message: String },
    /// A `visualizer@1` slot the app can't draw. Show the built-in one.
    #[error("visualizer: {message}")]
    InvalidVisualizer { message: String },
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
            E::SizeMismatch {
                track_id,
                expected,
                actual,
            } => SpiralError::SizeMismatch {
                track_id,
                expected,
                actual,
            },
            E::NotInCatalog { track_id } => SpiralError::NotInCatalog { track_id },
            E::InventoryRefused => SpiralError::InventoryRefused,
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
