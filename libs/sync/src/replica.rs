//! A client's replica of one host's catalog, in its own SQLite file. Behind the
//! `client` feature.
//!
//! The replica holds what the records carry and nothing else: one table per
//! synced entity and the sync cursor. Albums and artists are not stored; they
//! are grouped from the tracks on read. There is no networking here: the
//! client fetches a [`Snapshot`] or a [`ChangesResponse`] over its own
//! transport and hands it (or its JSON bytes) to a [`Replica`].
//!
//! # Writes
//!
//! Rust owns the schema and every write. [`Replica::open`] creates or migrates
//! the file. [`Replica::apply_snapshot`] replaces everything and sets the
//! cursor; [`Replica::apply_changes`] applies a change set that continues from
//! the cursor and moves the cursor to the set's rev. Each apply is one
//! transaction: it lands whole or not at all. After each committed apply the
//! registered [`ReplicaListener`] hears which entities changed.
//!
//! # Readers
//!
//! Another connection (GRDB on iOS) may read the same file. What it can rely
//! on:
//!
//! - The file is in WAL mode. Reads never block an apply and an apply never
//!   blocks reads. A read transaction sees one committed state for as long as
//!   it is open, so it never sees half of an apply. Read several tables in one
//!   read transaction (GRDB's `read { }`) to get rows and a cursor from the
//!   same apply. Keep reads short: a long one holds back WAL checkpoints.
//! - `PRAGMA user_version` is the schema version, [`SCHEMA_VERSION`] at most.
//!   Migrations are append-only and only add tables, columns and indexes, so a
//!   reader built for one version keeps working with later ones. Open the
//!   file after [`Replica::open`] has run; before that it may not exist or
//!   have tables.
//! - A reader must not write. Open it read-only (GRDB `readonly = true`), and
//!   not with `immutable`: the file changes under it. Keep its directory
//!   writable: a read-only connection still creates the `-wal` and `-shm`
//!   files when they are missing.
//! - Writes from this connection are invisible to a reader's own change
//!   tracking (GRDB `ValueObservation` sees only its own connection's
//!   writes). Refresh on the listener instead.
//! - Foreign keys are declared (so GRDB can infer associations) but not
//!   enforced: the replica mirrors the host as it is. The host logs every
//!   cascade as its own delete, so after an apply a child row's parent is
//!   there whenever it is there on the host.
//!
//! # Schema
//!
//! Tables and columns are named as on the host. `tracks.artist_mbids` and
//! `tracks.album_artist_mbids` hold JSON arrays of strings (`[]` when empty).
//! Art link tables carry the image's registry fields (`artwork_hash`, `mime`,
//! `width`, `height`, `byte_size`) inline. `sync_cursor` has at most one row
//! (`id = 1`): the library and rev the replica holds; none before the first
//! snapshot. `tracks.audio_version` is opaque text, compared only for
//! equality.
//!
//! Offline downloads add four tables the device writes itself, never a sync
//! apply (see [`downloads`] for the rules):
//!
//! - `held_files`: each audio file the device holds and has verified: its
//!   track, audio version, size in bytes, and file name relative to the app's
//!   downloads folder. Use it to play a held track from its file.
//! - `held_reported`: the held set as the host last acknowledged it, so the
//!   next report can be a delta.
//! - `download_state`: one row (`id = 1`): the download plan last received
//!   from the host as JSON (`NULL` before the first), and whether the host
//!   asked for a full inventory.
//! - `plan_outbox`: plan edits made on the device that the host hasn't
//!   acknowledged yet, as JSON, in `seq` order.
//!
//! The listening history adds three tables (see [`listens`] for the rules):
//!
//! - `listen_events`: the host's listens, by id. `unconfirmed` marks those the
//!   host hasn't sent since they were uploaded or since it said to start over;
//!   count them like the rest.
//! - `listen_devices`: the devices they were heard on.
//! - `listen_state`: one row (`id = 1`): the place in the host's feed (`epoch`
//!   is `NULL` before the first page; `last_id` is the last listen it sent), and whether the host records history.
//!
//! Listens recorded here and not yet sent are in another file, which a reader
//! of this one doesn't see.

pub mod downloads;
pub mod listens;

use crate::ids::{LibraryId, Rev};
use crate::plan::{plan_sync, ResnapshotReason, SyncAction};
use crate::protocol::{Change, ChangeSet, ChangesResponse, HostState, Snapshot, SyncCursor};
use crate::records::{
    ArtLink, ArtworkInfo, Entity, GenreSetting, Playlist, PlaylistTrack, Record, RecordKey, Track,
    TrackLyrics,
};
use rusqlite::{params, Connection, OptionalExtension, Params, Row, TransactionBehavior};
use std::collections::HashSet;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// The replica schema's version (`PRAGMA user_version`): how many migrations
/// a replica this code opens has applied.
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// Append-only: never edit or reorder a shipped migration, add a new one.
/// Readers rely on later migrations only adding (see the module docs).
const MIGRATIONS: &[&str] = &[
    // 1: the catalog records and the cursor.
    "CREATE TABLE sync_cursor (
         id INTEGER PRIMARY KEY CHECK (id = 1),
         library_id TEXT NOT NULL,
         rev INTEGER NOT NULL CHECK (rev >= 0)
     );
     CREATE TABLE tracks (
         id TEXT PRIMARY KEY NOT NULL,
         title TEXT NOT NULL,
         artist TEXT,
         album TEXT,
         album_artist TEXT,
         track_number INTEGER,
         total_tracks INTEGER,
         disc_number INTEGER,
         total_discs INTEGER,
         year INTEGER,
         genre TEXT,
         duration_seconds REAL,
         sample_rate INTEGER,
         bitrate INTEGER,
         codec TEXT,
         date_added TEXT NOT NULL,
         recording_mbid TEXT,
         release_mbid TEXT,
         artist_mbids TEXT NOT NULL,
         album_artist_mbids TEXT NOT NULL,
         file_size INTEGER,
         file_mtime_ms INTEGER
     );
     CREATE TABLE playlists (
         id TEXT PRIMARY KEY NOT NULL,
         title TEXT NOT NULL,
         description TEXT,
         date_created TEXT NOT NULL,
         position TEXT NOT NULL,
         image_mode TEXT NOT NULL,
         cover_background TEXT,
         cover_background_end TEXT,
         cover_icon TEXT
     );
     CREATE TABLE playlist_tracks (
         playlist_id TEXT NOT NULL REFERENCES playlists(id),
         track_id TEXT NOT NULL REFERENCES tracks(id),
         position TEXT NOT NULL,
         PRIMARY KEY (playlist_id, track_id)
     );
     CREATE INDEX playlist_tracks_by_track ON playlist_tracks(track_id);
     CREATE TABLE track_lyrics (
         track_id TEXT PRIMARY KEY NOT NULL REFERENCES tracks(id),
         format TEXT NOT NULL,
         source TEXT,
         lines_json TEXT NOT NULL,
         plain_text TEXT NOT NULL
     );
     CREATE TABLE track_artwork (
         track_id TEXT NOT NULL REFERENCES tracks(id),
         kind TEXT NOT NULL,
         artwork_hash TEXT NOT NULL,
         mime TEXT NOT NULL,
         width INTEGER,
         height INTEGER,
         byte_size INTEGER NOT NULL,
         PRIMARY KEY (track_id, kind)
     );
     CREATE TABLE artist_artwork (
         artist_key TEXT NOT NULL,
         kind TEXT NOT NULL,
         artwork_hash TEXT NOT NULL,
         mime TEXT NOT NULL,
         width INTEGER,
         height INTEGER,
         byte_size INTEGER NOT NULL,
         PRIMARY KEY (artist_key, kind)
     );
     CREATE TABLE playlist_artwork (
         playlist_id TEXT NOT NULL REFERENCES playlists(id),
         kind TEXT NOT NULL,
         artwork_hash TEXT NOT NULL,
         mime TEXT NOT NULL,
         width INTEGER,
         height INTEGER,
         byte_size INTEGER NOT NULL,
         PRIMARY KEY (playlist_id, kind)
     );
     CREATE TABLE genre_settings (
         genre_key TEXT PRIMARY KEY NOT NULL,
         background_kind TEXT,
         background_start TEXT,
         background_end TEXT
     );",
    // 2: each track's audio version. Rows synced before it have none (''),
    // so the cursor goes too: the next sync takes a snapshot that fills it.
    "ALTER TABLE tracks ADD COLUMN audio_version TEXT NOT NULL DEFAULT '';
     DELETE FROM sync_cursor;",
    // 3: offline download bookkeeping (see `downloads`). The device writes
    // these; no sync apply touches them.
    "CREATE TABLE held_files (
         track_id TEXT PRIMARY KEY NOT NULL,
         audio_version TEXT NOT NULL,
         byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
         file_name TEXT NOT NULL UNIQUE
     );
     CREATE TABLE held_reported (
         track_id TEXT PRIMARY KEY NOT NULL,
         audio_version TEXT NOT NULL
     );
     CREATE TABLE download_state (
         id INTEGER PRIMARY KEY CHECK (id = 1),
         plan_json TEXT,
         inventory_needed INTEGER NOT NULL DEFAULT 0
     );
     INSERT INTO download_state (id) VALUES (1);
     CREATE TABLE plan_outbox (
         seq INTEGER PRIMARY KEY AUTOINCREMENT,
         edit_json TEXT NOT NULL
     );",
    // 4: the host's listening history (see `listens`).
    "CREATE TABLE listen_events (
         id TEXT PRIMARY KEY NOT NULL,
         track_id TEXT NOT NULL,
         started_at TEXT NOT NULL,
         ended_at TEXT NOT NULL,
         listened_seconds REAL NOT NULL,
         track_duration_seconds REAL,
         completion TEXT NOT NULL,
         device_id TEXT,
         profile_id TEXT,
         unconfirmed INTEGER NOT NULL DEFAULT 0
     );
     CREATE INDEX listen_events_by_track ON listen_events(track_id);
     CREATE TABLE listen_devices (
         id TEXT PRIMARY KEY NOT NULL,
         kind TEXT NOT NULL,
         name TEXT NOT NULL
     );
     CREATE TABLE listen_state (
         id INTEGER PRIMARY KEY CHECK (id = 1),
         epoch TEXT,
         seq INTEGER NOT NULL DEFAULT 0,
         last_id TEXT,
         recording INTEGER NOT NULL DEFAULT 1
     );
     INSERT INTO listen_state (id) VALUES (1);",
];

/// Why the replica couldn't be opened, read or written.
#[derive(Debug)]
pub enum ReplicaError {
    Sqlite(rusqlite::Error),
    /// The bytes handed to a `_json` method aren't the expected response.
    Json(serde_json::Error),
    /// The change set doesn't continue from the replica's cursor: another
    /// library, or a `since` other than the replica's rev (`replica` is `None`
    /// before the first snapshot). Nothing was written. Take a snapshot.
    CursorMismatch {
        replica: Option<SyncCursor>,
        library_id: LibraryId,
        since: Rev,
    },
    /// A change set whose `rev` is below its `since`. Nothing was written.
    BackwardsChangeSet {
        since: Rev,
        rev: Rev,
    },
    /// A rev too large for SQLite's 64-bit integers. Nothing was written.
    RevOutOfRange(Rev),
    /// The file's `user_version` is newer than [`SCHEMA_VERSION`]: a later
    /// version of the app wrote it.
    UnsupportedSchema {
        version: i64,
    },
    /// SQLite wouldn't put the file in WAL mode; it answered `mode`.
    NotWal {
        mode: String,
    },
    /// A downloaded file's size differs from the catalog's. Nothing was
    /// recorded: delete the file and download it again.
    SizeMismatch {
        track_id: String,
        expected: u64,
        actual: u64,
    },
    /// A download for a track the catalog no longer has (deleted while it
    /// downloaded). Nothing was recorded: delete the file.
    NotInCatalog {
        track_id: String,
    },
    /// The host answered a full inventory with `inventory_needed`, which a
    /// host never does. Nothing was recorded.
    InventoryRefused,
}

impl ReplicaError {
    /// Whether the way forward is a fresh snapshot.
    pub fn needs_snapshot(&self) -> bool {
        matches!(self, ReplicaError::CursorMismatch { .. })
    }
}

impl fmt::Display for ReplicaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplicaError::Sqlite(e) => write!(f, "replica database: {e}"),
            ReplicaError::Json(e) => write!(f, "sync response: {e}"),
            ReplicaError::CursorMismatch {
                replica,
                library_id,
                since,
            } => {
                let held = match replica {
                    Some(c) => format!("library {} at rev {}", c.library_id, c.rev),
                    None => "nothing".to_string(),
                };
                write!(
                    f,
                    "changes for library {library_id} since rev {since} don't continue \
                     the replica, which holds {held}; take a snapshot"
                )
            }
            ReplicaError::BackwardsChangeSet { since, rev } => {
                write!(f, "change set goes back from rev {since} to rev {rev}")
            }
            ReplicaError::RevOutOfRange(rev) => write!(f, "rev {rev} is too large to store"),
            ReplicaError::UnsupportedSchema { version } => write!(
                f,
                "replica schema version {version} is newer than this app's {SCHEMA_VERSION}"
            ),
            ReplicaError::NotWal { mode } => {
                write!(f, "replica database is in {mode} journal mode, not WAL")
            }
            ReplicaError::SizeMismatch {
                track_id,
                expected,
                actual,
            } => write!(
                f,
                "download of track {track_id} is {actual} bytes, the catalog says {expected}"
            ),
            ReplicaError::NotInCatalog { track_id } => {
                write!(f, "track {track_id} is not in the catalog")
            }
            ReplicaError::InventoryRefused => {
                write!(
                    f,
                    "the host asked for an inventory in answer to an inventory"
                )
            }
        }
    }
}

impl std::error::Error for ReplicaError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReplicaError::Sqlite(e) => Some(e),
            ReplicaError::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for ReplicaError {
    fn from(e: rusqlite::Error) -> Self {
        ReplicaError::Sqlite(e)
    }
}

impl From<serde_json::Error> for ReplicaError {
    fn from(e: serde_json::Error) -> Self {
        ReplicaError::Json(e)
    }
}

type Result<T> = std::result::Result<T, ReplicaError>;

/// What one committed apply changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaUpdate {
    /// The cursor the replica now holds.
    pub cursor: SyncCursor,
    /// The entities with rows written or deleted, in [`Entity::ALL`] order.
    pub entities: Vec<Entity>,
    /// A snapshot replaced everything: refresh all of it. `entities` is then
    /// every entity.
    pub replaced: bool,
}

/// Hears about each committed apply, on the thread that applied it, after
/// the transaction commits. Never called for an apply that failed or wrote
/// nothing.
pub trait ReplicaListener: Send + Sync {
    fn replica_changed(&self, update: &ReplicaUpdate);
}

impl<F> ReplicaListener for F
where
    F: Fn(&ReplicaUpdate) + Send + Sync,
{
    fn replica_changed(&self, update: &ReplicaUpdate) {
        self(update)
    }
}

/// What [`Replica::apply_changes_response`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangesOutcome {
    /// The changes are applied (`entities` is empty when there were none).
    Applied(ReplicaUpdate),
    /// The host said to take a snapshot instead. Nothing was written.
    Resnapshot(ResnapshotReason),
}

/// The client's replica database. Holds the only writing connection.
pub struct Replica {
    conn: Connection,
    listener: Option<Arc<dyn ReplicaListener>>,
}

impl fmt::Debug for Replica {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Replica")
            .field("path", &self.conn.path())
            .field("listener", &self.listener.is_some())
            .finish()
    }
}

impl Replica {
    /// Opens the replica at `path`, creating it if needed, in WAL mode and
    /// migrated to [`SCHEMA_VERSION`]. Listens recorded here are lost when it
    /// closes: an app that plays opens it with
    /// [`open_with_unsent`](Self::open_with_unsent).
    pub fn open(path: impl AsRef<Path>) -> Result<Replica> {
        Self::open_attached(path.as_ref(), None)
    }

    /// [`open`](Self::open), keeping listens the host doesn't have yet in the
    /// file `unsent`, created if needed. One file serves every replica the app
    /// has: keep it when a replica is deleted.
    pub fn open_with_unsent(path: impl AsRef<Path>, unsent: impl AsRef<Path>) -> Result<Replica> {
        Self::open_attached(path.as_ref(), Some(unsent.as_ref()))
    }

    fn open_attached(path: &Path, unsent: Option<&Path>) -> Result<Replica> {
        let mut conn = Connection::open(path)?;
        // Declared foreign keys are for readers; the replica mirrors the host
        // as it is (see the module docs). The bundled SQLite turns them on by
        // default.
        conn.pragma_update(None, "foreign_keys", false)?;
        let mode: String =
            conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(ReplicaError::NotWal { mode });
        }
        // In WAL mode NORMAL can lose the last applies on power loss, never
        // corrupt the file. The cursor goes back with them, so the next sync
        // fetches them again.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        migrate(&mut conn)?;
        listens::attach_unsent(&mut conn, unsent)?;
        Ok(Replica {
            conn,
            listener: None,
        })
    }

    /// Sets (or with `None` removes) the listener told about each committed
    /// apply.
    pub fn set_listener(&mut self, listener: Option<Arc<dyn ReplicaListener>>) {
        self.listener = listener;
    }

    /// The library and rev the replica holds; `None` before its first
    /// snapshot.
    pub fn cursor(&self) -> Result<Option<SyncCursor>> {
        read_cursor(&self.conn)
    }

    /// What to fetch to catch up with `host` (see [`plan_sync`]).
    pub fn plan(&self, host: &HostState) -> Result<SyncAction> {
        Ok(plan_sync(self.cursor()?.as_ref(), host))
    }

    /// Replaces the whole replica with `snapshot` and takes its cursor, in
    /// one transaction.
    pub fn apply_snapshot(&mut self, snapshot: &Snapshot) -> Result<ReplicaUpdate> {
        let cursor = snapshot.cursor();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        listens::before_snapshot(&tx, cursor.library_id.as_str())?;
        for table in TABLES {
            tx.execute(&format!("DELETE FROM {}", table.name), [])?;
        }
        for t in &snapshot.tracks {
            upsert_track(&tx, t)?;
        }
        for p in &snapshot.playlists {
            upsert_playlist(&tx, p)?;
        }
        for pt in &snapshot.playlist_tracks {
            upsert_playlist_track(&tx, pt)?;
        }
        for l in &snapshot.track_lyrics {
            upsert_track_lyrics(&tx, l)?;
        }
        for l in &snapshot.track_artwork {
            upsert_art_link(&tx, &TRACK_ARTWORK, l)?;
        }
        for l in &snapshot.artist_artwork {
            upsert_art_link(&tx, &ARTIST_ARTWORK, l)?;
        }
        for l in &snapshot.playlist_artwork {
            upsert_art_link(&tx, &PLAYLIST_ARTWORK, l)?;
        }
        for g in &snapshot.genre_settings {
            upsert_genre_setting(&tx, g)?;
        }
        listens::after_catalog(&tx)?;
        write_cursor(&tx, &cursor)?;
        tx.commit()?;
        Ok(self.notify(ReplicaUpdate {
            cursor,
            entities: Entity::ALL.to_vec(),
            replaced: true,
        }))
    }

    /// Applies a change set that continues from the replica's cursor (same
    /// library, `since` equal to its rev) and moves the cursor to the set's
    /// rev, in one transaction. Any other set is a
    /// [`ReplicaError::CursorMismatch`] and writes nothing.
    ///
    /// A set with no changes and `since == rev` writes nothing and doesn't
    /// call the listener.
    pub fn apply_changes(&mut self, set: &ChangeSet) -> Result<ReplicaUpdate> {
        if set.rev < set.since {
            return Err(ReplicaError::BackwardsChangeSet {
                since: set.since,
                rev: set.rev,
            });
        }
        let cursor = set.cursor();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let replica = read_cursor(&tx)?;
        let continues = replica
            .as_ref()
            .is_some_and(|c| c.library_id == set.library_id && c.rev == set.since);
        if !continues {
            return Err(ReplicaError::CursorMismatch {
                replica,
                library_id: set.library_id.clone(),
                since: set.since,
            });
        }
        if set.changes.is_empty() && set.since == set.rev {
            return Ok(ReplicaUpdate {
                cursor,
                entities: Vec::new(),
                replaced: false,
            });
        }

        // The set holds each entity's latest change only, so a child can come
        // before its parent. Foreign keys aren't enforced, so order is free.
        let mut changed = HashSet::new();
        for change in &set.changes {
            match change {
                Change::Upsert { record, .. } => upsert(&tx, record)?,
                Change::Delete { key, .. } => delete(&tx, key)?,
            }
            changed.insert(change.key().entity());
        }
        listens::after_catalog(&tx)?;
        write_cursor(&tx, &cursor)?;
        tx.commit()?;
        Ok(self.notify(ReplicaUpdate {
            cursor,
            entities: Entity::ALL
                .into_iter()
                .filter(|e| changed.contains(e))
                .collect(),
            replaced: false,
        }))
    }

    /// Applies a host's answer to a changes request: its changes, or nothing
    /// when it says to take a snapshot.
    pub fn apply_changes_response(&mut self, response: &ChangesResponse) -> Result<ChangesOutcome> {
        match response {
            ChangesResponse::Changes(set) => self.apply_changes(set).map(ChangesOutcome::Applied),
            ChangesResponse::Resnapshot { reason, .. } => Ok(ChangesOutcome::Resnapshot(*reason)),
        }
    }

    /// [`Replica::apply_snapshot`] for the JSON body of `GET /v1/sync/snapshot`.
    pub fn apply_snapshot_json(&mut self, json: &[u8]) -> Result<ReplicaUpdate> {
        let snapshot: Snapshot = serde_json::from_slice(json)?;
        self.apply_snapshot(&snapshot)
    }

    /// [`Replica::apply_changes_response`] for the JSON body of
    /// `GET /v1/sync/changes`.
    pub fn apply_changes_json(&mut self, json: &[u8]) -> Result<ChangesOutcome> {
        let response: ChangesResponse = serde_json::from_slice(json)?;
        self.apply_changes_response(&response)
    }

    /// Everything the replica holds, as the snapshot it would take to build
    /// it, each table in primary-key order; `None` before its first snapshot.
    pub fn read_snapshot(&self) -> Result<Option<Snapshot>> {
        let tx = self.conn.unchecked_transaction()?;
        let Some(cursor) = read_cursor(&tx)? else {
            return Ok(None);
        };
        let snapshot = Snapshot {
            library_id: cursor.library_id,
            rev: cursor.rev,
            tracks: read_all(&tx, &TRACKS, track)?,
            playlists: read_all(&tx, &PLAYLISTS, playlist)?,
            playlist_tracks: read_all(&tx, &PLAYLIST_TRACKS, playlist_track)?,
            track_lyrics: read_all(&tx, &TRACK_LYRICS, track_lyrics)?,
            track_artwork: read_all(&tx, &TRACK_ARTWORK, art_link)?,
            artist_artwork: read_all(&tx, &ARTIST_ARTWORK, art_link)?,
            playlist_artwork: read_all(&tx, &PLAYLIST_ARTWORK, art_link)?,
            genre_settings: read_all(&tx, &GENRE_SETTINGS, genre_setting)?,
        };
        tx.commit()?;
        Ok(Some(snapshot))
    }

    /// Every track, by id. For callers that need one table, not
    /// [`Replica::read_snapshot`]'s copy of everything.
    pub fn read_tracks(&self) -> Result<Vec<Track>> {
        read_all(&self.conn, &TRACKS, track)
    }

    /// Every playlist, by id.
    pub fn read_playlists(&self) -> Result<Vec<Playlist>> {
        read_all(&self.conn, &PLAYLISTS, playlist)
    }

    /// Every playlist entry, by playlist id then track id.
    pub fn read_playlist_tracks(&self) -> Result<Vec<PlaylistTrack>> {
        read_all(&self.conn, &PLAYLIST_TRACKS, playlist_track)
    }

    /// Every track art link, by track id then kind.
    pub fn read_track_artwork(&self) -> Result<Vec<ArtLink>> {
        read_all(&self.conn, &TRACK_ARTWORK, art_link)
    }

    /// Every playlist art link, by playlist id then kind.
    pub fn read_playlist_artwork(&self) -> Result<Vec<ArtLink>> {
        read_all(&self.conn, &PLAYLIST_ARTWORK, art_link)
    }

    /// Every artist art link, by artist key then kind.
    pub fn read_artist_artwork(&self) -> Result<Vec<ArtLink>> {
        read_all(&self.conn, &ARTIST_ARTWORK, art_link)
    }

    fn notify(&self, update: ReplicaUpdate) -> ReplicaUpdate {
        if let Some(listener) = &self.listener {
            listener.replica_changed(&update);
        }
        update
    }
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let applied = usize::try_from(version)
        .ok()
        .filter(|&v| v <= MIGRATIONS.len())
        .ok_or(ReplicaError::UnsupportedSchema { version })?;
    for (done, sql) in MIGRATIONS.iter().enumerate().skip(applied) {
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", done + 1)?;
    }
    tx.commit()?;
    Ok(())
}

fn read_cursor(conn: &Connection) -> Result<Option<SyncCursor>> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT library_id, rev FROM sync_cursor WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    row.map(|(library_id, rev)| {
        let rev =
            u64::try_from(rev).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, rev))?;
        Ok(SyncCursor {
            library_id: LibraryId::new(library_id),
            rev: Rev(rev),
        })
    })
    .transpose()
}

fn write_cursor(conn: &Connection, cursor: &SyncCursor) -> Result<()> {
    let rev = i64::try_from(cursor.rev.0).map_err(|_| ReplicaError::RevOutOfRange(cursor.rev))?;
    conn.execute(
        "INSERT INTO sync_cursor (id, library_id, rev) VALUES (1, ?1, ?2)
         ON CONFLICT (id) DO UPDATE SET library_id = excluded.library_id, rev = excluded.rev",
        params![cursor.library_id.as_str(), rev],
    )?;
    Ok(())
}

/// One replicated table: its name, primary key, and every column with the
/// key columns first, in the order the row functions read and bind them.
struct Table {
    name: &'static str,
    key: &'static [&'static str],
    columns: &'static [&'static str],
    /// Built on first use, so a large apply doesn't rebuild it for each row.
    sql: OnceLock<TableSql>,
}

struct TableSql {
    upsert: String,
    delete: String,
    select_all: String,
}

static TRACKS: Table = Table {
    name: "tracks",
    sql: OnceLock::new(),
    key: &["id"],
    columns: &[
        "id",
        "title",
        "artist",
        "album",
        "album_artist",
        "track_number",
        "total_tracks",
        "disc_number",
        "total_discs",
        "year",
        "genre",
        "duration_seconds",
        "sample_rate",
        "bitrate",
        "codec",
        "date_added",
        "recording_mbid",
        "release_mbid",
        "artist_mbids",
        "album_artist_mbids",
        "file_size",
        "file_mtime_ms",
        "audio_version",
    ],
};

static PLAYLISTS: Table = Table {
    name: "playlists",
    sql: OnceLock::new(),
    key: &["id"],
    columns: &[
        "id",
        "title",
        "description",
        "date_created",
        "position",
        "image_mode",
        "cover_background",
        "cover_background_end",
        "cover_icon",
    ],
};

static PLAYLIST_TRACKS: Table = Table {
    name: "playlist_tracks",
    sql: OnceLock::new(),
    key: &["playlist_id", "track_id"],
    columns: &["playlist_id", "track_id", "position"],
};

static TRACK_LYRICS: Table = Table {
    name: "track_lyrics",
    sql: OnceLock::new(),
    key: &["track_id"],
    columns: &["track_id", "format", "source", "lines_json", "plain_text"],
};

static TRACK_ARTWORK: Table = Table {
    name: "track_artwork",
    sql: OnceLock::new(),
    key: &["track_id", "kind"],
    columns: &[
        "track_id",
        "kind",
        "artwork_hash",
        "mime",
        "width",
        "height",
        "byte_size",
    ],
};

static ARTIST_ARTWORK: Table = Table {
    name: "artist_artwork",
    sql: OnceLock::new(),
    key: &["artist_key", "kind"],
    columns: &[
        "artist_key",
        "kind",
        "artwork_hash",
        "mime",
        "width",
        "height",
        "byte_size",
    ],
};

static PLAYLIST_ARTWORK: Table = Table {
    name: "playlist_artwork",
    sql: OnceLock::new(),
    key: &["playlist_id", "kind"],
    columns: &[
        "playlist_id",
        "kind",
        "artwork_hash",
        "mime",
        "width",
        "height",
        "byte_size",
    ],
};

static GENRE_SETTINGS: Table = Table {
    name: "genre_settings",
    sql: OnceLock::new(),
    key: &["genre_key"],
    columns: &[
        "genre_key",
        "background_kind",
        "background_start",
        "background_end",
    ],
};

static TABLES: [&Table; 8] = [
    &TRACKS,
    &PLAYLISTS,
    &PLAYLIST_TRACKS,
    &TRACK_LYRICS,
    &TRACK_ARTWORK,
    &ARTIST_ARTWORK,
    &PLAYLIST_ARTWORK,
    &GENRE_SETTINGS,
];

impl Table {
    fn sql(&self) -> &TableSql {
        self.sql.get_or_init(|| {
            let placeholders: Vec<String> =
                (1..=self.columns.len()).map(|i| format!("?{i}")).collect();
            let updates: Vec<String> = self.columns[self.key.len()..]
                .iter()
                .map(|c| format!("{c} = excluded.{c}"))
                .collect();
            let by_key: Vec<String> = self
                .key
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{c} = ?{}", i + 1))
                .collect();
            TableSql {
                upsert: format!(
                    "INSERT INTO {} ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {}",
                    self.name,
                    self.columns.join(", "),
                    placeholders.join(", "),
                    self.key.join(", "),
                    updates.join(", ")
                ),
                delete: format!("DELETE FROM {} WHERE {}", self.name, by_key.join(" AND ")),
                select_all: format!(
                    "SELECT {} FROM {} ORDER BY {}",
                    self.columns.join(", "),
                    self.name,
                    self.key.join(", ")
                ),
            }
        })
    }
}

fn exec(conn: &Connection, sql: &str, params: impl Params) -> Result<()> {
    conn.prepare_cached(sql)?.execute(params)?;
    Ok(())
}

fn upsert(conn: &Connection, record: &Record) -> Result<()> {
    match record {
        Record::Track(t) => upsert_track(conn, t),
        Record::Playlist(p) => upsert_playlist(conn, p),
        Record::PlaylistTrack(pt) => upsert_playlist_track(conn, pt),
        Record::TrackLyrics(l) => upsert_track_lyrics(conn, l),
        Record::TrackArtwork(l) => upsert_art_link(conn, &TRACK_ARTWORK, l),
        Record::ArtistArtwork(l) => upsert_art_link(conn, &ARTIST_ARTWORK, l),
        Record::PlaylistArtwork(l) => upsert_art_link(conn, &PLAYLIST_ARTWORK, l),
        Record::GenreSetting(g) => upsert_genre_setting(conn, g),
    }
}

fn delete(conn: &Connection, key: &RecordKey) -> Result<()> {
    match key {
        RecordKey::Track { id } => exec(conn, &TRACKS.sql().delete, [id]),
        RecordKey::Playlist { id } => exec(conn, &PLAYLISTS.sql().delete, [id]),
        RecordKey::PlaylistTrack {
            playlist_id,
            track_id,
        } => exec(conn, &PLAYLIST_TRACKS.sql().delete, [playlist_id, track_id]),
        RecordKey::TrackLyrics { track_id } => exec(conn, &TRACK_LYRICS.sql().delete, [track_id]),
        RecordKey::TrackArtwork { owner, kind } => {
            exec(conn, &TRACK_ARTWORK.sql().delete, [owner, kind])
        }
        RecordKey::ArtistArtwork { owner, kind } => {
            exec(conn, &ARTIST_ARTWORK.sql().delete, [owner, kind])
        }
        RecordKey::PlaylistArtwork { owner, kind } => {
            exec(conn, &PLAYLIST_ARTWORK.sql().delete, [owner, kind])
        }
        RecordKey::GenreSetting { genre_key } => {
            exec(conn, &GENRE_SETTINGS.sql().delete, [genre_key])
        }
    }
}

fn upsert_track(conn: &Connection, t: &Track) -> Result<()> {
    exec(
        conn,
        &TRACKS.sql().upsert,
        params![
            t.id,
            t.title,
            t.artist,
            t.album,
            t.album_artist,
            t.track_number,
            t.total_tracks,
            t.disc_number,
            t.total_discs,
            t.year,
            t.genre,
            t.duration_seconds,
            t.sample_rate,
            t.bitrate,
            t.codec,
            t.date_added,
            t.recording_mbid,
            t.release_mbid,
            serde_json::to_string(&t.artist_mbids)?,
            serde_json::to_string(&t.album_artist_mbids)?,
            t.file_size,
            t.file_mtime_ms,
            t.audio_version,
        ],
    )
}

fn upsert_playlist(conn: &Connection, p: &Playlist) -> Result<()> {
    exec(
        conn,
        &PLAYLISTS.sql().upsert,
        params![
            p.id,
            p.title,
            p.description,
            p.date_created,
            p.position,
            p.image_mode,
            p.cover_background,
            p.cover_background_end,
            p.cover_icon,
        ],
    )
}

fn upsert_playlist_track(conn: &Connection, pt: &PlaylistTrack) -> Result<()> {
    exec(
        conn,
        &PLAYLIST_TRACKS.sql().upsert,
        params![pt.playlist_id, pt.track_id, pt.position],
    )
}

fn upsert_track_lyrics(conn: &Connection, l: &TrackLyrics) -> Result<()> {
    exec(
        conn,
        &TRACK_LYRICS.sql().upsert,
        params![l.track_id, l.format, l.source, l.lines_json, l.plain_text],
    )
}

fn upsert_art_link(conn: &Connection, table: &Table, l: &ArtLink) -> Result<()> {
    let a = &l.artwork;
    exec(
        conn,
        &table.sql().upsert,
        params![
            l.owner,
            l.kind,
            a.hash,
            a.mime,
            a.width,
            a.height,
            a.byte_size
        ],
    )
}

fn upsert_genre_setting(conn: &Connection, g: &GenreSetting) -> Result<()> {
    exec(
        conn,
        &GENRE_SETTINGS.sql().upsert,
        params![
            g.genre_key,
            g.background_kind,
            g.background_start,
            g.background_end
        ],
    )
}

fn read_all<T>(
    conn: &Connection,
    table: &Table,
    map: impl Fn(&Row) -> Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = conn.prepare(&table.sql().select_all)?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(map(row)?);
    }
    Ok(out)
}

fn track(r: &Row) -> Result<Track> {
    Ok(Track {
        id: r.get(0)?,
        title: r.get(1)?,
        artist: r.get(2)?,
        album: r.get(3)?,
        album_artist: r.get(4)?,
        track_number: r.get(5)?,
        total_tracks: r.get(6)?,
        disc_number: r.get(7)?,
        total_discs: r.get(8)?,
        year: r.get(9)?,
        genre: r.get(10)?,
        duration_seconds: r.get(11)?,
        sample_rate: r.get(12)?,
        bitrate: r.get(13)?,
        codec: r.get(14)?,
        date_added: r.get(15)?,
        recording_mbid: r.get(16)?,
        release_mbid: r.get(17)?,
        artist_mbids: serde_json::from_str(&r.get::<_, String>(18)?)?,
        album_artist_mbids: serde_json::from_str(&r.get::<_, String>(19)?)?,
        file_size: r.get(20)?,
        file_mtime_ms: r.get(21)?,
        audio_version: r.get(22)?,
    })
}

fn playlist(r: &Row) -> Result<Playlist> {
    Ok(Playlist {
        id: r.get(0)?,
        title: r.get(1)?,
        description: r.get(2)?,
        date_created: r.get(3)?,
        position: r.get(4)?,
        image_mode: r.get(5)?,
        cover_background: r.get(6)?,
        cover_background_end: r.get(7)?,
        cover_icon: r.get(8)?,
    })
}

fn playlist_track(r: &Row) -> Result<PlaylistTrack> {
    Ok(PlaylistTrack {
        playlist_id: r.get(0)?,
        track_id: r.get(1)?,
        position: r.get(2)?,
    })
}

fn track_lyrics(r: &Row) -> Result<TrackLyrics> {
    Ok(TrackLyrics {
        track_id: r.get(0)?,
        format: r.get(1)?,
        source: r.get(2)?,
        lines_json: r.get(3)?,
        plain_text: r.get(4)?,
    })
}

fn art_link(r: &Row) -> Result<ArtLink> {
    Ok(ArtLink {
        owner: r.get(0)?,
        kind: r.get(1)?,
        artwork: ArtworkInfo {
            hash: r.get(2)?,
            mime: r.get(3)?,
            width: r.get(4)?,
            height: r.get(5)?,
            byte_size: r.get(6)?,
        },
    })
}

fn genre_setting(r: &Row) -> Result<GenreSetting> {
    Ok(GenreSetting {
        genre_key: r.get(0)?,
        background_kind: r.get(1)?,
        background_start: r.get(2)?,
        background_end: r.get(3)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_table_has_columns_past_its_key() {
        // An upsert needs something to update.
        for table in TABLES {
            assert!(table.columns.len() > table.key.len(), "{}", table.name);
            assert_eq!(
                &table.columns[..table.key.len()],
                table.key,
                "{}",
                table.name
            );
        }
    }

    #[test]
    fn tables_match_the_schema() {
        let dir = tempfile::tempdir().unwrap();
        let replica = Replica::open(dir.path().join("replica.db")).unwrap();
        for table in TABLES {
            let mut stmt = replica
                .conn
                .prepare(&format!(
                    "SELECT name FROM pragma_table_info('{}')",
                    table.name
                ))
                .unwrap();
            let columns: Vec<String> = stmt
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(columns, table.columns, "{}", table.name);
        }
    }
}
