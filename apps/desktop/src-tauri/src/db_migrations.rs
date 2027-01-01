//! Versioned schema migrations for the library database.
//!
//! The schema version lives in SQLite's `PRAGMA user_version`. Migrations are
//! an append-only, ordered list: a fresh database runs all of them from empty,
//! and an existing database runs only the ones newer than its stored version.
//! That keeps a single source of truth for the schema and guarantees a
//! brand-new install and a long-lived library end up with the same shape.
//!
//! Rules for adding a migration:
//! - Append to [`MIGRATIONS`] with the next version number; never edit or
//!   reorder an existing entry (it has already run on users' databases).
//! - Do not reference the current schema from an old migration. Spell out the
//!   SQL it needs, so later changes can't alter what it does.
//! - Changing a primary key, unique constraint or column type requires
//!   rebuilding the table (create new, copy, drop, rename). `CREATE TABLE IF
//!   NOT EXISTS` never updates a table that already exists.
//! - Each migration runs in its own transaction together with its version
//!   bump, so a failure leaves the database at the previous version.
//! - Add a test below for what the migration does to existing data.
//! - Add a fixture for the version you are migrating *from* (see
//!   `tests/fixtures/db/`); a test fails until you do.
//!
//! Full process: `apps/desktop/docs/contributing/database-migrations.md`.

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};

struct Migration {
    version: i64,
    name: &'static str,
    up: fn(&Connection) -> Result<(), rusqlite::Error>,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "baseline",
        up: baseline_catch_up,
    },
    Migration {
        version: 2,
        name: "artist_images_single_key",
        up: artist_images_single_key,
    },
    Migration {
        version: 3,
        name: "library_sources",
        up: library_sources,
    },
    Migration {
        version: 4,
        name: "track_lyrics_attempts",
        up: track_lyrics_attempts,
    },
    Migration {
        version: 5,
        name: "genre_settings",
        up: genre_settings,
    },
    Migration {
        version: 6,
        name: "removed_tracks",
        up: removed_tracks,
    },
    Migration {
        version: 7,
        name: "reread_joined_artists",
        up: reread_joined_artists,
    },
    Migration {
        version: 8,
        name: "uuid_ids",
        up: uuid_ids,
    },
    Migration {
        version: 9,
        name: "library_meta_change_log",
        up: library_meta_change_log,
    },
    Migration {
        version: 10,
        name: "artwork_registry",
        up: artwork_registry,
    },
    Migration {
        version: 11,
        name: "artist_artwork_grouping_keys",
        up: artist_artwork_grouping_keys,
    },
    Migration {
        version: 12,
        name: "track_audio_version",
        up: track_audio_version,
    },
    Migration {
        version: 13,
        name: "listen_origins_and_feed",
        up: listen_origins_and_feed,
    },
];

fn latest_version() -> i64 {
    MIGRATIONS.last().map_or(0, |m| m.version)
}

fn other_error(message: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(message.into())
}

pub(crate) fn schema_version(conn: &Connection) -> Result<i64, rusqlite::Error> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

/// Bring `conn` up to the latest schema. `db_path` (when the database is a
/// file) is used to write a pre-migration backup next to it.
pub fn run(conn: &Connection, db_path: Option<&Path>) -> Result<(), rusqlite::Error> {
    let current = schema_version(conn)?;
    let latest = latest_version();
    if current > latest {
        return Err(other_error(format!(
            "library database is schema version {current}, but this version of Spiral only \
             understands up to {latest}; update Spiral to open it"
        )));
    }
    if current == latest {
        return Ok(());
    }

    // Skip the backup for a brand-new (empty) database: nothing to lose.
    if current > 0 || table_exists(conn, "tracks")? {
        if let Some(path) = db_path {
            backup_before_migrating(conn, path, current)?;
        }
    }

    // Table rebuilds need foreign keys off, and the pragma is a no-op inside a
    // transaction, so toggle it around the whole run.
    let foreign_keys: bool = conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let result = apply_pending(conn, current, latest);
    if foreign_keys {
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    }
    result
}

fn apply_pending(conn: &Connection, current: i64, target: i64) -> Result<(), rusqlite::Error> {
    for migration in MIGRATIONS
        .iter()
        .filter(|m| m.version > current && m.version <= target)
    {
        let wrap = |e: rusqlite::Error| {
            other_error(format!(
                "migration {} ({}) failed: {e}",
                migration.version, migration.name
            ))
        };
        conn.execute_batch("BEGIN IMMEDIATE")?;
        let outcome = (migration.up)(conn)
            .and_then(|()| {
                conn.execute_batch(&format!("PRAGMA user_version = {}", migration.version))
            })
            .and_then(|()| check_foreign_keys(conn));
        match outcome {
            Ok(()) => conn.execute_batch("COMMIT")?,
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(wrap(e));
            }
        }
    }
    Ok(())
}

fn check_foreign_keys(conn: &Connection) -> Result<(), rusqlite::Error> {
    let violations: i64 =
        conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })?;
    if violations > 0 {
        return Err(other_error(format!(
            "{violations} foreign key violation(s) after migration"
        )));
    }
    Ok(())
}

/// Copy the database to `<name>.bak-v<version>` before changing it, so a bad
/// migration is recoverable. Uses `VACUUM INTO`, which yields a consistent
/// copy even with the database open.
fn backup_before_migrating(
    conn: &Connection,
    db_path: &Path,
    version: i64,
) -> Result<(), rusqlite::Error> {
    let Some(file_name) = db_path.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };
    let backup = db_path.with_file_name(format!("{file_name}.bak-v{version}"));
    if backup.exists() {
        // Keep the first backup taken from this version; it predates any
        // attempted migration.
        return Ok(());
    }
    conn.execute("VACUUM INTO ?1", [backup.to_string_lossy().as_ref()])?;
    Ok(())
}

pub(crate) fn table_exists(conn: &Connection, table: &str) -> Result<bool, rusqlite::Error> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
}

pub(crate) fn table_columns(
    conn: &Connection,
    table: &str,
) -> Result<Vec<String>, rusqlite::Error> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql)?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(columns)
}

/// v1: everything that existed before versioning. Creates missing tables and
/// adds any column an older release didn't have, so it is safe on an empty
/// database, a current one, and a legacy one with no recorded version.
const BASELINE_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS tracks (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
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
  file_path TEXT NOT NULL UNIQUE,
  art_path TEXT,
  date_added TEXT NOT NULL,
  play_count INTEGER NOT NULL DEFAULT 0,
  last_played_at TEXT,
  rating INTEGER NOT NULL DEFAULT 0,
  recording_mbid TEXT,
  release_mbid TEXT,
  artist_mbids TEXT,
  album_artist_mbids TEXT
);

CREATE TABLE IF NOT EXISTS listen_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
  started_at TEXT NOT NULL,
  ended_at TEXT NOT NULL,
  listened_seconds REAL NOT NULL,
  library_listened_seconds REAL NOT NULL DEFAULT 0,
  skin_listened_seconds REAL NOT NULL DEFAULT 0,
  track_duration_seconds REAL,
  completion TEXT NOT NULL,
  source TEXT NOT NULL DEFAULT 'library',
  ui_mode TEXT NOT NULL DEFAULT 'library',
  theme_id TEXT,
  theme_name TEXT,
  skin_id TEXT,
  skin_name TEXT,
  visualizer_id TEXT,
  visualizer_name TEXT
);

CREATE INDEX IF NOT EXISTS idx_listen_events_ended_at ON listen_events(ended_at);
CREATE INDEX IF NOT EXISTS idx_listen_events_track_id ON listen_events(track_id);

CREATE TABLE IF NOT EXISTS playlists (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  title TEXT NOT NULL,
  description TEXT,
  date_created TEXT NOT NULL,
  last_used_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS playlist_tracks (
  playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
  track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  PRIMARY KEY (playlist_id, track_id)
);

CREATE TABLE IF NOT EXISTS artist_images (
  artist_key TEXT NOT NULL PRIMARY KEY,
  art_path TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS track_lyrics (
  track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
  format TEXT NOT NULL DEFAULT 'plain',
  source TEXT,
  lines_json TEXT NOT NULL,
  plain_text TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS musicbrainz_entities (
  kind TEXT NOT NULL,
  mbid TEXT NOT NULL,
  json TEXT NOT NULL,
  fetched_at TEXT NOT NULL,
  PRIMARY KEY (kind, mbid)
);
";

fn baseline_catch_up(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(BASELINE_SCHEMA)?;

    let track_columns = table_columns(conn, "tracks")?;

    if !track_columns.iter().any(|c| c == "date_added") {
        conn.execute(
            "ALTER TABLE tracks ADD COLUMN date_added TEXT NOT NULL DEFAULT ''",
            [],
        )?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE tracks SET date_added = ?1 WHERE date_added = ''",
            params![now],
        )?;
    }

    if !track_columns.iter().any(|c| c == "play_count") {
        conn.execute(
            "ALTER TABLE tracks ADD COLUMN play_count INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }

    if !track_columns.iter().any(|c| c == "last_played_at") {
        conn.execute("ALTER TABLE tracks ADD COLUMN last_played_at TEXT", [])?;
    }

    if !track_columns.iter().any(|c| c == "rating") {
        conn.execute(
            "ALTER TABLE tracks ADD COLUMN rating INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }

    if !track_columns.iter().any(|c| c == "sample_rate") {
        conn.execute("ALTER TABLE tracks ADD COLUMN sample_rate INTEGER", [])?;
    }
    if !track_columns.iter().any(|c| c == "bitrate") {
        conn.execute("ALTER TABLE tracks ADD COLUMN bitrate INTEGER", [])?;
    }
    if !track_columns.iter().any(|c| c == "codec") {
        conn.execute("ALTER TABLE tracks ADD COLUMN codec TEXT", [])?;
    }
    if !track_columns.iter().any(|c| c == "total_tracks") {
        conn.execute("ALTER TABLE tracks ADD COLUMN total_tracks INTEGER", [])?;
    }
    if !track_columns.iter().any(|c| c == "total_discs") {
        conn.execute("ALTER TABLE tracks ADD COLUMN total_discs INTEGER", [])?;
    }
    if !track_columns.iter().any(|c| c == "recording_mbid") {
        conn.execute("ALTER TABLE tracks ADD COLUMN recording_mbid TEXT", [])?;
    }
    if !track_columns.iter().any(|c| c == "release_mbid") {
        conn.execute("ALTER TABLE tracks ADD COLUMN release_mbid TEXT", [])?;
    }
    if !track_columns.iter().any(|c| c == "artist_mbids") {
        conn.execute("ALTER TABLE tracks ADD COLUMN artist_mbids TEXT", [])?;
    }
    if !track_columns.iter().any(|c| c == "album_artist_mbids") {
        conn.execute("ALTER TABLE tracks ADD COLUMN album_artist_mbids TEXT", [])?;
    }

    let playlist_columns = table_columns(conn, "playlists")?;
    if !playlist_columns.iter().any(|c| c == "image_mode") {
        conn.execute(
            "ALTER TABLE playlists ADD COLUMN image_mode TEXT NOT NULL DEFAULT 'generated'",
            [],
        )?;
    }
    if !playlist_columns.iter().any(|c| c == "custom_image_path") {
        conn.execute(
            "ALTER TABLE playlists ADD COLUMN custom_image_path TEXT",
            [],
        )?;
    }
    if !playlist_columns.iter().any(|c| c == "cover_background") {
        conn.execute("ALTER TABLE playlists ADD COLUMN cover_background TEXT", [])?;
    }
    if !playlist_columns.iter().any(|c| c == "cover_background_end") {
        conn.execute(
            "ALTER TABLE playlists ADD COLUMN cover_background_end TEXT",
            [],
        )?;
    }
    if !playlist_columns.iter().any(|c| c == "cover_icon") {
        conn.execute("ALTER TABLE playlists ADD COLUMN cover_icon TEXT", [])?;
    }
    if !playlist_columns.iter().any(|c| c == "position") {
        conn.execute(
            "ALTER TABLE playlists ADD COLUMN position INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
        let ids: Vec<i64> = {
            let mut stmt =
                conn.prepare("SELECT id FROM playlists ORDER BY title COLLATE NOCASE, id ASC")?;
            let ids = stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            ids
        };
        for (position, id) in ids.iter().enumerate() {
            conn.execute(
                "UPDATE playlists SET position = ?1 WHERE id = ?2",
                params![position as i64, id],
            )?;
        }
    }

    if !table_exists(conn, "track_lyrics")? {
        conn.execute_batch(
            "CREATE TABLE track_lyrics (
                track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
                format TEXT NOT NULL DEFAULT 'plain',
                source TEXT,
                lines_json TEXT NOT NULL,
                plain_text TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL
            );",
        )?;
    }

    if !table_exists(conn, "listen_events")? {
        conn.execute_batch(
            "CREATE TABLE listen_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
                started_at TEXT NOT NULL,
                ended_at TEXT NOT NULL,
                listened_seconds REAL NOT NULL,
                library_listened_seconds REAL NOT NULL DEFAULT 0,
                skin_listened_seconds REAL NOT NULL DEFAULT 0,
                track_duration_seconds REAL,
                completion TEXT NOT NULL,
                source TEXT NOT NULL DEFAULT 'library',
                ui_mode TEXT NOT NULL DEFAULT 'library',
                theme_id TEXT,
                theme_name TEXT,
                skin_id TEXT,
                skin_name TEXT,
                visualizer_id TEXT,
                visualizer_name TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_listen_events_ended_at ON listen_events(ended_at);
            CREATE INDEX IF NOT EXISTS idx_listen_events_track_id ON listen_events(track_id);",
        )?;
    } else {
        let listen_columns = table_columns(conn, "listen_events")?;
        if !listen_columns.iter().any(|c| c == "ui_mode") {
            conn.execute(
                "ALTER TABLE listen_events ADD COLUMN ui_mode TEXT NOT NULL DEFAULT 'library'",
                [],
            )?;
        }
        if !listen_columns
            .iter()
            .any(|c| c == "library_listened_seconds")
        {
            conn.execute(
                "ALTER TABLE listen_events ADD COLUMN library_listened_seconds REAL NOT NULL DEFAULT 0",
                [],
            )?;
            // Best-effort backfill: attribute prior totals to the stamped ui_mode.
            conn.execute(
                "UPDATE listen_events SET library_listened_seconds = listened_seconds
                 WHERE ui_mode = 'library' OR ui_mode IS NULL OR ui_mode = ''",
                [],
            )?;
        }
        if !listen_columns.iter().any(|c| c == "skin_listened_seconds") {
            conn.execute(
                "ALTER TABLE listen_events ADD COLUMN skin_listened_seconds REAL NOT NULL DEFAULT 0",
                [],
            )?;
            conn.execute(
                "UPDATE listen_events SET skin_listened_seconds = listened_seconds
                 WHERE ui_mode = 'skin'",
                [],
            )?;
        }
        if !listen_columns.iter().any(|c| c == "theme_name") {
            conn.execute("ALTER TABLE listen_events ADD COLUMN theme_name TEXT", [])?;
        }
        if listen_columns.iter().any(|c| c == "skin_view_id") {
            // Drop unused Phase 1 column (SQLite 3.35+).
            let _ = conn.execute("ALTER TABLE listen_events DROP COLUMN skin_view_id", []);
        }
    }

    if !table_exists(conn, "musicbrainz_entities")? {
        conn.execute_batch(
            "CREATE TABLE musicbrainz_entities (
                kind TEXT NOT NULL,
                mbid TEXT NOT NULL,
                json TEXT NOT NULL,
                fetched_at TEXT NOT NULL,
                PRIMARY KEY (kind, mbid)
            );",
        )?;
    }

    Ok(())
}

/// v2: `artist_images` was keyed by `(artist_key, browse_mode)` in older
/// releases and by `artist_key` alone now. `CREATE TABLE IF NOT EXISTS` left
/// the old key in place, so upserts failed with "ON CONFLICT clause does not
/// match any PRIMARY KEY or UNIQUE constraint". Rebuild with the new key.
fn artist_images_single_key(conn: &Connection) -> Result<(), rusqlite::Error> {
    let single_key = {
        let mut stmt =
            conn.prepare("SELECT name FROM pragma_table_info('artist_images') WHERE pk > 0")?;
        let pk = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        pk == ["artist_key"]
    };
    if single_key {
        return Ok(());
    }

    conn.execute_batch(
        "CREATE TABLE artist_images_new (
            artist_key TEXT NOT NULL PRIMARY KEY,
            art_path TEXT NOT NULL
        );
        -- Old rows could hold one image per browse mode; keep the newest.
        INSERT INTO artist_images_new (artist_key, art_path)
            SELECT artist_key, art_path FROM artist_images
            WHERE rowid IN (SELECT MAX(rowid) FROM artist_images GROUP BY artist_key);
        DROP TABLE artist_images;
        ALTER TABLE artist_images_new RENAME TO artist_images;",
    )
}

/// v3: a library is its Spiral folder plus music folders ("sources"), and a
/// track is a path relative to its source's root instead of an absolute path.
///
/// - A `root_path` that isn't absolute is relative to the Spiral folder, so a
///   source inside it follows the Spiral folder when that moves. `path_format`
///   NULL means Spiral's built-in format, and `import_target` marks where new
///   imports are copied (at most one row).
/// - Tracks in the Spiral folder's `Tracks` folder move to a `Tracks` source,
///   organized and the import target.
/// - Any other track was referenced from where it lay. It is deleted with its
///   play history, playlist entries and lyrics; its file stays on disk.
///   Foreign keys are off while migrating, so the dependent rows are deleted
///   here rather than by cascade.
/// - With no track left there is no source: a brand-new database gets none,
///   and `sources::ensure_a_source` adds `Tracks` when the library opens.
///
/// The Spiral folder comes from the per-connection `temp.spiral_folder` table
/// that `db::open` fills in before migrating. When it isn't known (an
/// in-memory database) no track can be placed, so every track is deleted.
/// Remember which LRCLIB results were applied to a track, so the picker can
/// mark options the user has already tried.
fn track_lyrics_attempts(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE track_lyrics_attempts (
            track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
            lrclib_id INTEGER NOT NULL,
            applied_at TEXT NOT NULL,
            PRIMARY KEY (track_id, lrclib_id)
        );",
    )
}

/// Per-genre settings the user has chosen, keyed by the lowercase genre name.
/// A genre without a row uses the defaults; each later setting is its own column.
fn genre_settings(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE genre_settings (
            genre_key TEXT PRIMARY KEY,
            background_kind TEXT CHECK (background_kind IN ('color', 'theme_solid')),
            background_start TEXT,
            background_end TEXT
        );",
    )
}

/// Files a user removed from the library but left on disk, so rescans don't
/// add them back. Deleted with their source.
fn removed_tracks(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE removed_tracks (
            source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
            rel_path TEXT NOT NULL,
            path_key TEXT NOT NULL,
            removed_at TEXT NOT NULL,
            PRIMARY KEY (source_id, path_key)
        );",
    )
}

/// Tracks whose artists may still be joined with `\0` or `/` (read before
/// those were split) get a stat no file has, so the next scan re-reads them.
/// Missing tracks keep their stat: they can't be re-read, a returning file is
/// re-read anyway, and the stat is what lets a scan find them if they moved.
fn reread_joined_artists(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "UPDATE tracks SET file_size = -1, file_mtime_ms = -1
         WHERE missing_since IS NULL
           AND (instr(artist, char(0)) > 0 OR instr(artist, '/') > 0
                OR instr(album_artist, char(0)) > 0 OR instr(album_artist, '/') > 0);",
    )
}

/// Tracks, playlists and listen events get UUIDv7 text ids, the same value in
/// SQL, the app and the sync protocol. Each existing row's id carries its
/// creation time (`date_added`, `date_created`, `started_at`), so ids still
/// sort in the order rows were made.
///
/// - `playlist_tracks.position` and `playlists.position` (sidebar order) become
///   fractional position keys, so moving a track or a playlist rewrites only its
///   own row. `playlist_tracks` stays keyed by (playlist, track): a track is in a
///   playlist at most once.
/// - No old → new id map is kept. The saved playback queue
///   (`playback-session.json`) holds old track ids and is dropped on first read.
/// - Sources keep integer ids: they are local to one machine.
fn uuid_ids(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TEMP TABLE track_id_map (old_id INTEGER PRIMARY KEY, id TEXT NOT NULL);
        CREATE TEMP TABLE playlist_id_map (old_id INTEGER PRIMARY KEY, id TEXT NOT NULL);
        CREATE TEMP TABLE event_id_map (old_id INTEGER PRIMARY KEY, id TEXT NOT NULL);",
    )?;
    fill_uuid_map(
        conn,
        "track_id_map",
        "SELECT id, date_added FROM tracks ORDER BY id",
    )?;
    fill_uuid_map(
        conn,
        "playlist_id_map",
        "SELECT id, date_created FROM playlists ORDER BY id",
    )?;
    fill_uuid_map(
        conn,
        "event_id_map",
        "SELECT id, started_at FROM listen_events ORDER BY id",
    )?;

    conn.execute_batch(
        "CREATE TABLE tracks_new (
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
            source_id INTEGER NOT NULL REFERENCES sources(id),
            rel_path TEXT NOT NULL,
            art_path TEXT,
            date_added TEXT NOT NULL,
            play_count INTEGER NOT NULL DEFAULT 0,
            last_played_at TEXT,
            rating INTEGER NOT NULL DEFAULT 0,
            recording_mbid TEXT,
            release_mbid TEXT,
            artist_mbids TEXT,
            album_artist_mbids TEXT,
            missing_since TEXT,
            file_size INTEGER,
            file_mtime_ms INTEGER,
            UNIQUE (source_id, rel_path)
        );
        INSERT INTO tracks_new
            SELECT m.id, t.title, t.artist, t.album, t.album_artist, t.track_number,
                   t.total_tracks, t.disc_number, t.total_discs, t.year, t.genre,
                   t.duration_seconds, t.sample_rate, t.bitrate, t.codec, t.source_id,
                   t.rel_path, t.art_path, t.date_added, t.play_count, t.last_played_at,
                   t.rating, t.recording_mbid, t.release_mbid, t.artist_mbids,
                   t.album_artist_mbids, t.missing_since, t.file_size, t.file_mtime_ms
            FROM tracks t JOIN track_id_map m ON m.old_id = t.id;

        CREATE TABLE listen_events_new (
            id TEXT PRIMARY KEY NOT NULL,
            track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
            started_at TEXT NOT NULL,
            ended_at TEXT NOT NULL,
            listened_seconds REAL NOT NULL,
            library_listened_seconds REAL NOT NULL DEFAULT 0,
            skin_listened_seconds REAL NOT NULL DEFAULT 0,
            track_duration_seconds REAL,
            completion TEXT NOT NULL,
            source TEXT NOT NULL DEFAULT 'library',
            ui_mode TEXT NOT NULL DEFAULT 'library',
            theme_id TEXT,
            theme_name TEXT,
            skin_id TEXT,
            skin_name TEXT,
            visualizer_id TEXT,
            visualizer_name TEXT
        );
        INSERT INTO listen_events_new
            SELECT e.id, t.id, l.started_at, l.ended_at, l.listened_seconds,
                   l.library_listened_seconds, l.skin_listened_seconds,
                   l.track_duration_seconds, l.completion, l.source, l.ui_mode,
                   l.theme_id, l.theme_name, l.skin_id, l.skin_name,
                   l.visualizer_id, l.visualizer_name
            FROM listen_events l
            JOIN event_id_map e ON e.old_id = l.id
            JOIN track_id_map t ON t.old_id = l.track_id;

        CREATE TABLE playlists_new (
            id TEXT PRIMARY KEY NOT NULL,
            title TEXT NOT NULL,
            description TEXT,
            date_created TEXT NOT NULL,
            last_used_at TEXT NOT NULL,
            image_mode TEXT NOT NULL DEFAULT 'generated',
            custom_image_path TEXT,
            cover_background TEXT,
            cover_background_end TEXT,
            cover_icon TEXT,
            position TEXT NOT NULL
        );
        -- Position keys are filled in below, in the current sidebar order.
        INSERT INTO playlists_new
            SELECT m.id, p.title, p.description, p.date_created, p.last_used_at,
                   p.image_mode, p.custom_image_path, p.cover_background,
                   p.cover_background_end, p.cover_icon, ''
            FROM playlists p JOIN playlist_id_map m ON m.old_id = p.id;

        CREATE TABLE playlist_tracks_new (
            playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
            track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
            position TEXT NOT NULL,
            PRIMARY KEY (playlist_id, track_id)
        );

        CREATE TABLE track_lyrics_new (
            track_id TEXT PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
            format TEXT NOT NULL DEFAULT 'plain',
            source TEXT,
            lines_json TEXT NOT NULL,
            plain_text TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL
        );
        INSERT INTO track_lyrics_new
            SELECT m.id, l.format, l.source, l.lines_json, l.plain_text, l.updated_at
            FROM track_lyrics l JOIN track_id_map m ON m.old_id = l.track_id;

        CREATE TABLE track_lyrics_attempts_new (
            track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
            lrclib_id INTEGER NOT NULL,
            applied_at TEXT NOT NULL,
            PRIMARY KEY (track_id, lrclib_id)
        );
        INSERT INTO track_lyrics_attempts_new
            SELECT m.id, a.lrclib_id, a.applied_at
            FROM track_lyrics_attempts a JOIN track_id_map m ON m.old_id = a.track_id;",
    )?;

    // Position keys follow each playlist's current order.
    let rows: Vec<(String, String)> = conn
        .prepare(
            "SELECT p.id, t.id FROM playlist_tracks pt
             JOIN playlist_id_map p ON p.old_id = pt.playlist_id
             JOIN track_id_map t ON t.old_id = pt.track_id
             ORDER BY pt.playlist_id, pt.position, pt.track_id",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut insert = conn.prepare(
        "INSERT INTO playlist_tracks_new (playlist_id, track_id, position)
         VALUES (?1, ?2, ?3)",
    )?;
    let mut index_in_playlist = 0;
    for (i, (playlist_id, track_id)) in rows.iter().enumerate() {
        if i > 0 && rows[i - 1].0 != *playlist_id {
            index_in_playlist = 0;
        }
        insert.execute(params![
            playlist_id,
            track_id,
            migration_position_key(index_in_playlist),
        ])?;
        index_in_playlist += 1;
    }

    let playlists_in_order: Vec<String> = conn
        .prepare(
            "SELECT m.id FROM playlists p JOIN playlist_id_map m ON m.old_id = p.id
             ORDER BY p.position, p.id",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut set_position = conn.prepare("UPDATE playlists_new SET position = ?1 WHERE id = ?2")?;
    for (index, playlist_id) in playlists_in_order.iter().enumerate() {
        set_position.execute(params![migration_position_key(index), playlist_id])?;
    }

    conn.execute_batch(
        "DROP TABLE playlist_tracks;
        DROP TABLE track_lyrics_attempts;
        DROP TABLE track_lyrics;
        DROP TABLE listen_events;
        DROP TABLE playlists;
        DROP TABLE tracks;
        ALTER TABLE tracks_new RENAME TO tracks;
        ALTER TABLE playlists_new RENAME TO playlists;
        ALTER TABLE playlist_tracks_new RENAME TO playlist_tracks;
        ALTER TABLE listen_events_new RENAME TO listen_events;
        ALTER TABLE track_lyrics_new RENAME TO track_lyrics;
        ALTER TABLE track_lyrics_attempts_new RENAME TO track_lyrics_attempts;
        CREATE INDEX idx_listen_events_ended_at ON listen_events(ended_at);
        CREATE INDEX idx_listen_events_track_id ON listen_events(track_id);
        CREATE INDEX idx_playlist_tracks_order ON playlist_tracks(playlist_id, position, track_id);
        CREATE INDEX idx_playlist_tracks_track ON playlist_tracks(track_id);
        DROP TABLE temp.track_id_map;
        DROP TABLE temp.playlist_id_map;
        DROP TABLE temp.event_id_map;",
    )
}

/// Give every row of `select_sql` (`old id, creation time`) a UUIDv7 stamped
/// with its creation time, in `map_table`.
///
/// Ids must sort in creation order, but creation times are finer than the
/// millisecond a UUIDv7 holds, and a bulk import makes many rows a
/// millisecond. So rows are numbered in order (by time, then old id) and,
/// within one millisecond, the number goes in the id's 12 `rand_a` bits
/// (RFC 9562's counter method). More than 4096 rows in one millisecond carry
/// into the next one, which keeps the order. A time that doesn't parse counts
/// as now.
fn fill_uuid_map(
    conn: &Connection,
    map_table: &str,
    select_sql: &str,
) -> Result<(), rusqlite::Error> {
    let rows: Vec<(i64, String)> = conn
        .prepare(select_sql)?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let now = Utc::now();
    let mut stamped: Vec<(chrono::DateTime<Utc>, i64)> = rows
        .into_iter()
        .map(|(old_id, created_at)| {
            let created = chrono::DateTime::parse_from_rfc3339(&created_at)
                .map(|t| t.with_timezone(&Utc))
                .unwrap_or(now);
            (created, old_id)
        })
        .collect();
    stamped.sort();

    let mut insert = conn.prepare(&format!(
        "INSERT INTO {map_table} (old_id, id) VALUES (?1, ?2)"
    ))?;
    let mut last_ms: u64 = 0;
    let mut counter: u16 = 0;
    for (created, old_id) in stamped {
        let ms = created.timestamp_millis().max(0) as u64;
        if ms > last_ms {
            last_ms = ms;
            counter = 0;
        } else if counter == 0x0FFF {
            last_ms += 1;
            counter = 0;
        } else {
            counter += 1;
        }
        insert.execute(params![old_id, migration_uuid(last_ms, counter)])?;
    }
    Ok(())
}

/// Gives the library an identity and a change feed for sync.
///
/// - `library_meta` holds one row: the library's UUID, minted here and kept in
///   the database so it travels with backups and copies, and `rev`, a counter
///   that goes up by one for every logged change.
/// - `change_log` records which entity changed at which `rev`, with `delete`
///   rows as tombstones. It holds one row per entity (its latest change), so
///   "changes since rev N" is every row with `rev > N`. It stores no data: the
///   current row is read from its own table.
/// - Triggers on the catalog tables keep both in step, so every write path is
///   covered. They ignore columns that are not catalog data: play counts and
///   last played (caches recomputed from events), `playlists.last_used_at`, and
///   this machine's scan state (`source_id`, `rel_path`, `missing_since`).
///
/// Each logged table gets three triggers (insert, update, delete). For example,
/// on `playlists` the update trigger is:
///
/// ```sql
/// CREATE TRIGGER change_log_playlists_update AFTER UPDATE ON playlists
/// WHEN OLD.title IS NOT NEW.title OR OLD.description IS NOT NEW.description OR ...
/// BEGIN
///     UPDATE library_meta SET rev = rev + 1;
///     DELETE FROM change_log WHERE entity = 'playlist' AND entity_id = NEW.id;
///     INSERT INTO change_log (rev, entity, entity_id, op)
///         SELECT rev, 'playlist', NEW.id, 'upsert' FROM library_meta;
/// END;
/// ```
///
/// Nothing is backfilled: a client's first sync is a snapshot plus the current
/// `rev`, which starts at 0.
fn library_meta_change_log(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE library_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            library_id TEXT NOT NULL,
            rev INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE change_log (
            rev INTEGER PRIMARY KEY,
            entity TEXT NOT NULL,
            entity_id TEXT NOT NULL,
            op TEXT NOT NULL CHECK (op IN ('upsert', 'delete')),
            UNIQUE (entity, entity_id)
        );",
    )?;
    conn.execute(
        "INSERT INTO library_meta (id, library_id, rev) VALUES (1, ?1, 0)",
        [uuid::Uuid::now_v7().to_string()],
    )?;
    // The change triggers read `rev` from this row. Without it they would log
    // nothing and say nothing, so refuse to delete it.
    conn.execute_batch(
        "CREATE TRIGGER library_meta_keep_row BEFORE DELETE ON library_meta
        BEGIN
            SELECT RAISE(ABORT, 'library_meta must keep its one row');
        END;",
    )?;

    // (table, entity, id of a row as `<row>.` prefixed SQL, columns whose change counts)
    let tracked: [(&str, &str, &str, &[&str]); 5] = [
        (
            "tracks",
            "track",
            "{row}.id",
            &[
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
                "art_path",
                "rating",
                "recording_mbid",
                "release_mbid",
                "artist_mbids",
                "album_artist_mbids",
                // A changed file (same id, new audio) must reach clients.
                "file_size",
                "file_mtime_ms",
            ],
        ),
        (
            "playlists",
            "playlist",
            "{row}.id",
            &[
                "title",
                "description",
                "position",
                "image_mode",
                "custom_image_path",
                "cover_background",
                "cover_background_end",
                "cover_icon",
            ],
        ),
        (
            "playlist_tracks",
            "playlist_track",
            "{row}.playlist_id || ':' || {row}.track_id",
            &["position"],
        ),
        (
            "track_lyrics",
            "track_lyrics",
            "{row}.track_id",
            &["format", "source", "lines_json", "plain_text"],
        ),
        (
            "artist_images",
            "artist_image",
            "{row}.artist_key",
            &["art_path"],
        ),
    ];
    for (table, entity, id_sql, columns) in tracked {
        let log = |row: &str, op: &str| {
            let id = id_sql.replace("{row}", row);
            format!(
                // Delete then insert, not `INSERT OR REPLACE`: a statement that fires a trigger
                // overrides the conflict clause of the trigger's own statements.
                "UPDATE library_meta SET rev = rev + 1;
                DELETE FROM change_log WHERE entity = '{entity}' AND entity_id = {id};
                INSERT INTO change_log (rev, entity, entity_id, op)
                    SELECT rev, '{entity}', {id}, '{op}' FROM library_meta;"
            )
        };
        let changed = columns
            .iter()
            .map(|c| format!("OLD.{c} IS NOT NEW.{c}"))
            .collect::<Vec<_>>()
            .join(" OR ");
        conn.execute_batch(&format!(
            "CREATE TRIGGER change_log_{table}_insert AFTER INSERT ON {table}
            BEGIN {insert} END;
            CREATE TRIGGER change_log_{table}_update AFTER UPDATE ON {table}
            WHEN {changed}
            BEGIN {update} END;
            CREATE TRIGGER change_log_{table}_delete AFTER DELETE ON {table}
            BEGIN {delete} END;",
            insert = log("NEW", "upsert"),
            update = log("NEW", "upsert"),
            delete = log("OLD", "delete"),
        ))?;
    }
    Ok(())
}

/// Art moves from file paths to a content-addressed registry, so every art
/// change is a row change the change log sees.
///
/// - `artwork` has one row per distinct image, keyed by the SHA-256 (hex) of
///   its bytes. A row never changes: other bytes are another hash.
/// - `artwork_file` lists where copies of an image live, relative to the
///   Spiral folder and always under `Artwork/`. Several files may share a hash
///   (two albums with the same cover each keep their own `front.*`). Which
///   files exist is this machine's business and is not logged.
/// - `track_artwork`, `artist_artwork` and `playlist_artwork` link an entity
///   and a `kind` (`front`, `portrait`, `cover`; open text, checked in Rust) to
///   an image. They replace `tracks.art_path`, `artist_images` and
///   `playlists.custom_image_path`, which are dropped.
/// - The links and `genre_settings` join the change log; `artwork` and
///   `artwork_file` stay out of it. Log rows for the dropped `artist_image`
///   entity are deleted.
///
/// Every track, artist portrait and custom playlist cover is backfilled from
/// the art it shows today: `art_path`, else the album folder's `front.*` from
/// the track's tags (artists: `Artwork/artists/<key>/portrait.*`). The bytes
/// are read and hashed, and a file outside `Artwork/` (art cached in app data)
/// is copied into it. A file that is missing or can't be read gets no link.
/// The backfill is not logged, as v9 logged nothing for existing rows. The
/// Spiral folder comes from `temp.spiral_folder`; without one (an in-memory
/// database) nothing is backfilled.
fn artwork_registry(conn: &Connection) -> Result<(), rusqlite::Error> {
    // What each entity shows today, read before the old columns go.
    let tracks: Vec<V10TrackArt> = conn
        .prepare(
            "SELECT id, art_path, album_artist, artist, album, title, track_number
             FROM tracks ORDER BY id",
        )?
        .query_map([], |row| {
            Ok(V10TrackArt {
                id: row.get(0)?,
                art_path: row.get(1)?,
                album_artist: row.get(2)?,
                artist: row.get(3)?,
                album: row.get(4)?,
                title: row.get(5)?,
                track_number: row.get(6)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let artists: Vec<(String, String)> = conn
        .prepare("SELECT artist_key, art_path FROM artist_images ORDER BY artist_key")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let playlists: Vec<(String, String, String)> = conn
        .prepare(
            "SELECT id, title, custom_image_path FROM playlists
             WHERE image_mode = 'custom' AND custom_image_path IS NOT NULL ORDER BY id",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;

    conn.execute_batch(
        "CREATE TABLE artwork (
            hash TEXT PRIMARY KEY,
            mime TEXT NOT NULL,
            width INTEGER,
            height INTEGER,
            byte_size INTEGER NOT NULL
        );
        CREATE TABLE artwork_file (
            rel_path TEXT PRIMARY KEY,
            hash TEXT NOT NULL REFERENCES artwork(hash) ON DELETE CASCADE,
            size INTEGER NOT NULL,
            mtime_ms INTEGER NOT NULL
        );
        CREATE INDEX idx_artwork_file_hash ON artwork_file(hash);

        CREATE TABLE tracks_new (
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
            source_id INTEGER NOT NULL REFERENCES sources(id),
            rel_path TEXT NOT NULL,
            date_added TEXT NOT NULL,
            play_count INTEGER NOT NULL DEFAULT 0,
            last_played_at TEXT,
            rating INTEGER NOT NULL DEFAULT 0,
            recording_mbid TEXT,
            release_mbid TEXT,
            artist_mbids TEXT,
            album_artist_mbids TEXT,
            missing_since TEXT,
            file_size INTEGER,
            file_mtime_ms INTEGER,
            UNIQUE (source_id, rel_path)
        );
        INSERT INTO tracks_new
            SELECT id, title, artist, album, album_artist, track_number, total_tracks,
                   disc_number, total_discs, year, genre, duration_seconds, sample_rate,
                   bitrate, codec, source_id, rel_path, date_added, play_count,
                   last_played_at, rating, recording_mbid, release_mbid, artist_mbids,
                   album_artist_mbids, missing_since, file_size, file_mtime_ms
            FROM tracks;

        CREATE TABLE playlists_new (
            id TEXT PRIMARY KEY NOT NULL,
            title TEXT NOT NULL,
            description TEXT,
            date_created TEXT NOT NULL,
            last_used_at TEXT NOT NULL,
            image_mode TEXT NOT NULL DEFAULT 'generated',
            cover_background TEXT,
            cover_background_end TEXT,
            cover_icon TEXT,
            position TEXT NOT NULL
        );
        INSERT INTO playlists_new
            SELECT id, title, description, date_created, last_used_at, image_mode,
                   cover_background, cover_background_end, cover_icon, position
            FROM playlists;

        -- Their change-log triggers go with them and are made again below.
        DROP TABLE tracks;
        DROP TABLE playlists;
        DROP TABLE artist_images;
        ALTER TABLE tracks_new RENAME TO tracks;
        ALTER TABLE playlists_new RENAME TO playlists;

        CREATE TABLE track_artwork (
            track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
            kind TEXT NOT NULL,
            artwork_hash TEXT NOT NULL REFERENCES artwork(hash),
            PRIMARY KEY (track_id, kind)
        );
        CREATE INDEX idx_track_artwork_hash ON track_artwork(artwork_hash);
        CREATE TABLE artist_artwork (
            artist_key TEXT NOT NULL,
            kind TEXT NOT NULL,
            artwork_hash TEXT NOT NULL REFERENCES artwork(hash),
            PRIMARY KEY (artist_key, kind)
        );
        CREATE INDEX idx_artist_artwork_hash ON artist_artwork(artwork_hash);
        CREATE TABLE playlist_artwork (
            playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
            kind TEXT NOT NULL,
            artwork_hash TEXT NOT NULL REFERENCES artwork(hash),
            PRIMARY KEY (playlist_id, kind)
        );
        CREATE INDEX idx_playlist_artwork_hash ON playlist_artwork(artwork_hash);

        DELETE FROM change_log WHERE entity = 'artist_image';",
    )?;

    if let Some(root) = migration_spiral_folder(conn)? {
        v10_backfill(conn, &root, &tracks, &artists, &playlists)?;
    }

    // (table, entity, id of a row as `<row>.` prefixed SQL, columns whose change counts)
    let tracked: [(&str, &str, &str, &[&str]); 6] = [
        (
            "tracks",
            "track",
            "{row}.id",
            &[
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
                "rating",
                "recording_mbid",
                "release_mbid",
                "artist_mbids",
                "album_artist_mbids",
                // A changed file (same id, new audio) must reach clients.
                "file_size",
                "file_mtime_ms",
            ],
        ),
        (
            "playlists",
            "playlist",
            "{row}.id",
            &[
                "title",
                "description",
                "position",
                "image_mode",
                "cover_background",
                "cover_background_end",
                "cover_icon",
            ],
        ),
        (
            "track_artwork",
            "track_artwork",
            "{row}.track_id || ':' || {row}.kind",
            &["artwork_hash"],
        ),
        (
            // `kind` never holds ':', so the key splits at the last one.
            "artist_artwork",
            "artist_artwork",
            "{row}.artist_key || ':' || {row}.kind",
            &["artwork_hash"],
        ),
        (
            "playlist_artwork",
            "playlist_artwork",
            "{row}.playlist_id || ':' || {row}.kind",
            &["artwork_hash"],
        ),
        (
            "genre_settings",
            "genre_setting",
            "{row}.genre_key",
            &["background_kind", "background_start", "background_end"],
        ),
    ];
    for (table, entity, id_sql, columns) in tracked {
        let log = |row: &str, op: &str| {
            let id = id_sql.replace("{row}", row);
            format!(
                "UPDATE library_meta SET rev = rev + 1;
                DELETE FROM change_log WHERE entity = '{entity}' AND entity_id = {id};
                INSERT INTO change_log (rev, entity, entity_id, op)
                    SELECT rev, '{entity}', {id}, '{op}' FROM library_meta;"
            )
        };
        let changed = columns
            .iter()
            .map(|c| format!("OLD.{c} IS NOT NEW.{c}"))
            .collect::<Vec<_>>()
            .join(" OR ");
        // As in v9, an update that changes a row's key is not logged as such:
        // the app moves a link by deleting it and inserting the new one.
        conn.execute_batch(&format!(
            "CREATE TRIGGER change_log_{table}_insert AFTER INSERT ON {table}
            BEGIN {insert} END;
            CREATE TRIGGER change_log_{table}_update AFTER UPDATE ON {table}
            WHEN {changed}
            BEGIN {update} END;
            CREATE TRIGGER change_log_{table}_delete AFTER DELETE ON {table}
            BEGIN {delete} END;",
            insert = log("NEW", "upsert"),
            update = log("NEW", "upsert"),
            delete = log("OLD", "delete"),
        ))?;
    }
    Ok(())
}

/// A track's art as v9 stored it, read by [`artwork_registry`].
struct V10TrackArt {
    id: String,
    art_path: Option<String>,
    album_artist: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    title: String,
    track_number: Option<i32>,
}

/// Image extensions v9 looked for, in the order it looked.
const V10_IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];

fn v10_backfill(
    conn: &Connection,
    root: &Path,
    tracks: &[V10TrackArt],
    artists: &[(String, String)],
    playlists: &[(String, String, String)],
) -> Result<(), rusqlite::Error> {
    let artwork = root.join("Artwork");
    // An album's tracks share its front: read and record each file once.
    let mut recorded: std::collections::HashMap<PathBuf, String> = std::collections::HashMap::new();
    for track in tracks {
        let album_dir = artwork
            .join("albums")
            .join(v10_album_artist(
                track.album_artist.as_deref(),
                track.artist.as_deref(),
            ))
            .join(v10_sanitize(
                track
                    .album
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Unknown Album"),
            ));
        let current = v10_stored_file(root, track.art_path.as_deref())
            .or_else(|| v10_find_role_image(&album_dir, "front"));
        let Some(current) = current else { continue };
        let hash = match recorded.get(&current) {
            Some(hash) => Some(hash.clone()),
            None => v10_record_track_art(conn, root, &artwork, &album_dir, track, &current)?,
        };
        if let Some(hash) = hash {
            recorded.insert(current, hash.clone());
            conn.execute(
                "INSERT OR REPLACE INTO track_artwork (track_id, kind, artwork_hash)
                 VALUES (?1, 'front', ?2)",
                params![track.id, hash],
            )?;
        }
    }

    for (artist_key, art_path) in artists {
        let dir = artwork
            .join("artists")
            .join(v10_sanitize(artist_key.trim()));
        let current =
            v10_stored_file(root, Some(art_path)).or_else(|| v10_find_role_image(&dir, "portrait"));
        let Some(current) = current else { continue };
        let Some(bytes) = v10_read(&current) else {
            continue;
        };
        let dest = if current.starts_with(&artwork) {
            current
        } else {
            dir.join(format!("portrait.{}", v10_ext(&bytes)))
        };
        if let Some(hash) = v10_register(conn, root, &dest, &bytes)? {
            conn.execute(
                "INSERT OR REPLACE INTO artist_artwork (artist_key, kind, artwork_hash)
                 VALUES (?1, 'portrait', ?2)",
                params![artist_key, hash],
            )?;
        }
    }

    for (playlist_id, title, path) in playlists {
        let Some(current) = v10_stored_file(root, Some(path)) else {
            continue;
        };
        let Some(bytes) = v10_read(&current) else {
            continue;
        };
        let dest = if current.starts_with(&artwork) {
            current
        } else {
            artwork.join("playlists").join(format!(
                "{playlist_id}-{}.{}",
                v10_sanitize(title.trim()),
                v10_ext(&bytes)
            ))
        };
        if let Some(hash) = v10_register(conn, root, &dest, &bytes)? {
            conn.execute(
                "INSERT OR REPLACE INTO playlist_artwork (playlist_id, kind, artwork_hash)
                 VALUES (?1, 'cover', ?2)",
                params![playlist_id, hash],
            )?;
        }
    }
    Ok(())
}

/// Record the art file a track shows (`current`), copying art from outside
/// `Artwork/` into its album folder: as the folder's front when it has none,
/// else as an override named for the track. Returns the image's hash.
fn v10_record_track_art(
    conn: &Connection,
    root: &Path,
    artwork: &Path,
    album_dir: &Path,
    track: &V10TrackArt,
    current: &Path,
) -> Result<Option<String>, rusqlite::Error> {
    let Some(bytes) = v10_read(current) else {
        return Ok(None);
    };
    let dest = if current.starts_with(artwork) {
        current.to_path_buf()
    } else {
        let ext = v10_ext(&bytes);
        match v10_find_role_image(album_dir, "front") {
            Some(front) if v10_read(&front).as_deref() == Some(bytes.as_slice()) => front,
            Some(_) => {
                let number = track
                    .track_number
                    .map_or_else(|| "00".to_string(), |n| format!("{n:02}"));
                let name = format!("{number} - {} - front", v10_sanitize(track.title.trim()));
                v10_free_name(album_dir, &name, ext, &bytes)
            }
            None => album_dir.join(format!("front.{ext}")),
        }
    };
    v10_register(conn, root, &dest, &bytes)
}

/// A stored v9 art path that names an existing file: absolute as it is,
/// relative to the Spiral folder when it has only plain segments.
fn v10_stored_file(root: &Path, stored: Option<&str>) -> Option<PathBuf> {
    let stored = stored.map(str::trim).filter(|s| !s.is_empty())?;
    let path = if Path::new(stored).is_absolute() {
        PathBuf::from(stored)
    } else {
        let mut path = root.to_path_buf();
        for segment in stored.split(['/', '\\']).filter(|s| !s.is_empty()) {
            let mut parts = Path::new(segment).components();
            match (parts.next(), parts.next()) {
                (Some(std::path::Component::Normal(name)), None) => path.push(name),
                _ => return None,
            }
        }
        path
    };
    path.is_file().then_some(path)
}

/// `<stem>.<ext>` in `dir` as v9 found it: the known extensions in order, then
/// any case.
fn v10_find_role_image(dir: &Path, stem: &str) -> Option<PathBuf> {
    for ext in V10_IMAGE_EXTENSIONS {
        let candidate = dir.join(format!("{stem}.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((file_stem, ext)) = name.rsplit_once('.') else {
            continue;
        };
        if file_stem.eq_ignore_ascii_case(stem)
            && V10_IMAGE_EXTENSIONS
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
            && entry.path().is_file()
        {
            return Some(entry.path());
        }
    }
    None
}

fn v10_read(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok().filter(|bytes| !bytes.is_empty())
}

/// `<name>.<ext>` in `dir`, or with a short hash added when another image has
/// that name. An existing file with these bytes is reused.
fn v10_free_name(dir: &Path, name: &str, ext: &str, bytes: &[u8]) -> PathBuf {
    let plain = dir.join(format!("{name}.{ext}"));
    if !plain.exists() || v10_read(&plain).as_deref() == Some(bytes) {
        return plain;
    }
    dir.join(format!("{name}-{}.{ext}", &v10_hash(bytes)[..8]))
}

/// Make sure `dest` holds `bytes`, then record the image and the file.
/// `None` when the copy can't be written.
fn v10_register(
    conn: &Connection,
    root: &Path,
    dest: &Path,
    bytes: &[u8],
) -> Result<Option<String>, rusqlite::Error> {
    if v10_read(dest).as_deref() != Some(bytes) {
        let written = dest
            .parent()
            .is_some_and(|parent| std::fs::create_dir_all(parent).is_ok())
            && std::fs::write(dest, bytes).is_ok();
        if !written {
            return Ok(None);
        }
    }
    let Some(rel_path) = migration_relative_path(dest, root) else {
        return Ok(None);
    };
    let Ok(meta) = std::fs::metadata(dest) else {
        return Ok(None);
    };
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64);
    let hash = v10_hash(bytes);
    let (width, height) = v10_dimensions(bytes).unzip();
    conn.execute(
        "INSERT OR IGNORE INTO artwork (hash, mime, width, height, byte_size)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![hash, v10_mime(bytes), width, height, bytes.len() as i64],
    )?;
    conn.execute(
        "INSERT OR REPLACE INTO artwork_file (rel_path, hash, size, mtime_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params![rel_path, hash, meta.len() as i64, mtime_ms],
    )?;
    Ok(Some(hash))
}

fn v10_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

fn v10_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.starts_with(b"BM") {
        "image/bmp"
    } else {
        "image/jpeg"
    }
}

fn v10_ext(bytes: &[u8]) -> &'static str {
    match v10_mime(bytes) {
        "image/png" => "png",
        "image/webp" => "webp",
        _ => "jpg",
    }
}

/// Width and height from the image header, without decoding it.
fn v10_dimensions(bytes: &[u8]) -> Option<(i64, i64)> {
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    Some((i64::from(w), i64::from(h)))
}

/// The album artist folder name v9 used.
fn v10_album_artist(album_artist: Option<&str>, artist: Option<&str>) -> String {
    v10_sanitize(
        album_artist
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| artist.map(str::trim).filter(|s| !s.is_empty()))
            .unwrap_or("Unknown Artist"),
    )
}

/// A folder or file name as v9 made it from a tag.
fn v10_sanitize(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
        .collect();
    let trimmed = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.chars().all(|c| c == '.' || c == ' ') {
        "Unknown".to_string()
    } else {
        trimmed
    }
}

/// A UUIDv7 for `unix_ms` with `counter` (12 bits) in `rand_a` and random
/// `rand_b`.
fn migration_uuid(unix_ms: u64, counter: u16) -> String {
    let mut bytes = [0u8; 10];
    bytes[0] = ((counter >> 8) & 0x0F) as u8;
    bytes[1] = (counter & 0xFF) as u8;
    bytes[2..].copy_from_slice(&uuid::Uuid::now_v7().as_bytes()[8..]);
    uuid::Builder::from_unix_timestamp_millis(unix_ms, &bytes)
        .into_uuid()
        .to_string()
}

/// The `index`th key of a run of fractional position keys, in the format of
/// the `fractional-indexing` library (base 62, a head letter giving the integer
/// part's length: `a0`…`az`, then `b00`…). Spelled out here so later changes to
/// the app's key generator can't alter what migration 8 does.
fn migration_position_key(index: usize) -> String {
    const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut remaining = index;
    let mut len = 1u32;
    while remaining >= 62usize.pow(len) {
        remaining -= 62usize.pow(len);
        len += 1;
    }
    let mut digits = vec![b'0'; len as usize];
    for slot in digits.iter_mut().rev() {
        *slot = DIGITS[remaining % 62];
        remaining /= 62;
    }
    let head = (b'a' + (len - 1) as u8) as char;
    format!("{head}{}", String::from_utf8(digits).expect("ascii digits"))
}

fn library_sources(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE sources (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            root_path TEXT,
            auto_organize INTEGER NOT NULL DEFAULT 0 CHECK (auto_organize IN (0, 1)),
            path_format TEXT,
            import_target INTEGER NOT NULL DEFAULT 0 CHECK (import_target IN (0, 1)),
            created_at TEXT NOT NULL
        );
        CREATE UNIQUE INDEX idx_sources_root ON sources(root_path);
        CREATE UNIQUE INDEX idx_sources_import_target ON sources(import_target)
            WHERE import_target = 1;
        CREATE TRIGGER sources_root_on_insert BEFORE INSERT ON sources
            WHEN new.root_path IS NULL
            BEGIN SELECT RAISE(ABORT, 'every source has a root'); END;
        CREATE TRIGGER sources_root_on_update BEFORE UPDATE OF id, root_path ON sources
            WHEN new.id != old.id OR new.root_path IS NULL
            BEGIN SELECT RAISE(ABORT, 'every source has a root'); END;

        CREATE TABLE tracks_new (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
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
            source_id INTEGER NOT NULL REFERENCES sources(id),
            rel_path TEXT NOT NULL,
            art_path TEXT,
            date_added TEXT NOT NULL,
            play_count INTEGER NOT NULL DEFAULT 0,
            last_played_at TEXT,
            rating INTEGER NOT NULL DEFAULT 0,
            recording_mbid TEXT,
            release_mbid TEXT,
            artist_mbids TEXT,
            album_artist_mbids TEXT,
            missing_since TEXT,
            file_size INTEGER,
            file_mtime_ms INTEGER,
            UNIQUE (source_id, rel_path)
        );",
    )?;

    // The tracks to keep, with their paths relative to the Tracks folder.
    let tracks_folder = migration_spiral_folder(conn)?.map(|f| f.join("Tracks"));
    let kept: Vec<(i64, String)> = conn
        .prepare("SELECT id, file_path FROM tracks ORDER BY id")?
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|(id, file_path)| {
            let root = tracks_folder.as_deref()?;
            Some((id, migration_relative_path(Path::new(&file_path), root)?))
        })
        .collect();

    if !kept.is_empty() {
        conn.execute(
            "INSERT INTO sources (name, root_path, auto_organize, import_target, created_at)
             VALUES ('Tracks', 'Tracks', 1, 1, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        let source_id = conn.last_insert_rowid();

        // Copy the columns this database has; very old libraries never gained
        // some of them, and their new-table defaults stand in.
        const COPIED_COLUMNS: &[&str] = &[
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
            "art_path",
            "date_added",
            "play_count",
            "last_played_at",
            "rating",
            "recording_mbid",
            "release_mbid",
            "artist_mbids",
            "album_artist_mbids",
        ];
        let existing = table_columns(conn, "tracks")?;
        let columns = COPIED_COLUMNS
            .iter()
            .filter(|c| existing.iter().any(|e| e == *c))
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        // OR IGNORE: two paths through a symlink can name one file. The first
        // row keeps it, and the other goes like a referenced track.
        let mut copy = conn.prepare(&format!(
            "INSERT OR IGNORE INTO tracks_new ({columns}, source_id, rel_path)
             SELECT {columns}, ?1, ?2 FROM tracks WHERE id = ?3"
        ))?;
        for (id, rel_path) in kept {
            copy.execute(params![source_id, rel_path, id])?;
        }
    }

    conn.execute_batch(
        "DELETE FROM listen_events WHERE track_id NOT IN (SELECT id FROM tracks_new);
        DELETE FROM playlist_tracks WHERE track_id NOT IN (SELECT id FROM tracks_new);
        DELETE FROM track_lyrics WHERE track_id NOT IN (SELECT id FROM tracks_new);
        -- Keep AUTOINCREMENT from reusing ids of tracks deleted before the rebuild.
        UPDATE sqlite_sequence
            SET seq = MAX(seq, COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'tracks'), 0))
            WHERE name = 'tracks_new';
        INSERT INTO sqlite_sequence (name, seq)
            SELECT 'tracks_new', seq FROM sqlite_sequence
            WHERE name = 'tracks'
              AND NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'tracks_new');
        DROP TABLE tracks;
        ALTER TABLE tracks_new RENAME TO tracks;",
    )
}

/// The `spiral-grouping` rules v11 re-keys to. This migration calls the crate
/// rather than spelling the rules out, so it stops compiling when they change:
/// then freeze the version 1 rules here and add a migration that re-keys to
/// the new ones.
const V11_RULES_VERSION: u32 = 1;
const _: () = assert!(
    spiral_grouping::RULES_VERSION == V11_RULES_VERSION,
    "grouping rules changed: see artist_artwork_grouping_keys"
);

/// What v10's UI keyed the unknown artist as: its translated text, in every
/// locale Spiral had shipped.
const V11_UNKNOWN_ARTIST_TEXT: &[&str] = &["Unknown Artist", "Unbekannter Interpret"];

/// The tags a v11 artist key comes from.
struct V11Tags {
    artist: Option<String>,
    album_artist: Option<String>,
}

impl spiral_grouping::GroupTrack for V11Tags {
    fn title(&self) -> &str {
        ""
    }
    fn artist(&self) -> Option<&str> {
        self.artist.as_deref()
    }
    fn album(&self) -> Option<&str> {
        None
    }
    fn album_artist(&self) -> Option<&str> {
        self.album_artist.as_deref()
    }
    fn disc_number(&self) -> Option<i64> {
        None
    }
    fn track_number(&self) -> Option<i64> {
        None
    }
    fn year(&self) -> Option<i64> {
        None
    }
}

/// v11: `artist_artwork` rows are owned by `spiral-grouping` artist keys, not
/// the keys the old TypeScript grouping made.
///
/// An old key was the album artist or a performer name, trimmed but not
/// normalized, or the translated "Unknown Artist" text. Each becomes:
/// - [`spiral_grouping::UNKNOWN`] when it is that text and no track is now
///   an artist by that name (a real artist called "Unknown Artist" keeps it);
/// - else the key normalized ([`spiral_grouping::normalize_name`]);
/// - else (nothing left once normalized) nothing: the row is deleted.
///
/// A key that is already [`spiral_grouping::UNKNOWN`] stays, so running this
/// again changes nothing.
///
/// Rows that land on one key and kind merge. The most recently set wins: the
/// one with the highest change-log revision. Rows the log has no entry for
/// (set before it existed) count as oldest; among those, the row whose key is
/// already the new key wins, else the one with the lowest old key. A moved
/// row is a delete and an insert, so the change log tombstones the old key.
fn artist_artwork_grouping_keys(conn: &Connection) -> Result<(), rusqlite::Error> {
    use spiral_grouping::{album_artist_key, is_unknown, normalize_name, performer_keys, UNKNOWN};
    use std::collections::{BTreeMap, HashSet};

    let mut current: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn.prepare("SELECT artist, album_artist FROM tracks")?;
        let rows = stmt.query_map([], |row| {
            Ok(V11Tags {
                artist: row.get(0)?,
                album_artist: row.get(1)?,
            })
        })?;
        for tags in rows {
            let tags = tags?;
            current.insert(album_artist_key(&tags));
            current.extend(performer_keys(&tags));
        }
    }

    // Each row with the revision that last set it (0 when the log has none).
    let rows: Vec<(String, String, String, i64)> = conn
        .prepare(
            "SELECT a.artist_key, a.kind, a.artwork_hash, COALESCE(MAX(c.rev), 0)
             FROM artist_artwork a
             LEFT JOIN change_log c
               ON c.entity = 'artist_artwork' AND c.entity_id = a.artist_key || ':' || a.kind
             GROUP BY a.artist_key, a.kind
             ORDER BY a.artist_key, a.kind",
        )?
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<_, _>>()?;

    let new_key = |old: &str| -> Option<String> {
        if is_unknown(old) {
            return Some(old.to_owned());
        }
        let normalized = normalize_name(old)?;
        if !current.contains(&normalized) && V11_UNKNOWN_ARTIST_TEXT.contains(&normalized.as_str())
        {
            return Some(UNKNOWN.to_owned());
        }
        Some(normalized)
    };

    // (new key, kind) -> (old key, hash, rev) of the row that keeps it.
    let mut winners: BTreeMap<(String, String), (String, String, i64)> = BTreeMap::new();
    for (old, kind, hash, rev) in &rows {
        let Some(new) = new_key(old) else { continue };
        let exact = *old == new;
        winners
            .entry((new.clone(), kind.clone()))
            .and_modify(|winner| {
                // Rows come lowest old key first, so at an equal revision
                // only an exact key displaces.
                let newer = *rev > winner.2;
                let tie_and_exact = *rev == winner.2 && exact && winner.0 != new;
                if newer || tie_and_exact {
                    *winner = (old.clone(), hash.clone(), *rev);
                }
            })
            .or_insert_with(|| (old.clone(), hash.clone(), *rev));
    }

    for (old, kind, _, _) in &rows {
        let stays = new_key(old).is_some_and(|new| {
            new == *old
                && winners
                    .get(&(new.clone(), kind.clone()))
                    .is_some_and(|(winner, _, _)| winner == old)
        });
        if !stays {
            conn.execute(
                "DELETE FROM artist_artwork WHERE artist_key = ?1 AND kind = ?2",
                params![old, kind],
            )?;
        }
    }
    for ((new, kind), (old, hash, _)) in &winners {
        if new != old {
            conn.execute(
                "INSERT INTO artist_artwork (artist_key, kind, artwork_hash) VALUES (?1, ?2, ?3)",
                params![new, kind, hash],
            )?;
        }
    }
    Ok(())
}

/// v12: `tracks.audio_version`, a track's audio identity for offline
/// downloads. It starts at 1 for every track; the app bumps it when a file's
/// audio changes outside Spiral (not when Spiral writes tags). Clients get it
/// as opaque text and compare it only for equality.
///
/// The track update trigger is rebuilt so a bump is logged like any other
/// track change. Its body is v10's with `audio_version` added.
fn track_audio_version(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "ALTER TABLE tracks ADD COLUMN audio_version INTEGER NOT NULL DEFAULT 1;
        DROP TRIGGER change_log_tracks_update;
        CREATE TRIGGER change_log_tracks_update AFTER UPDATE ON tracks
            WHEN OLD.title IS NOT NEW.title OR OLD.artist IS NOT NEW.artist
              OR OLD.album IS NOT NEW.album OR OLD.album_artist IS NOT NEW.album_artist
              OR OLD.track_number IS NOT NEW.track_number
              OR OLD.total_tracks IS NOT NEW.total_tracks
              OR OLD.disc_number IS NOT NEW.disc_number OR OLD.total_discs IS NOT NEW.total_discs
              OR OLD.year IS NOT NEW.year OR OLD.genre IS NOT NEW.genre
              OR OLD.duration_seconds IS NOT NEW.duration_seconds
              OR OLD.sample_rate IS NOT NEW.sample_rate OR OLD.bitrate IS NOT NEW.bitrate
              OR OLD.codec IS NOT NEW.codec OR OLD.rating IS NOT NEW.rating
              OR OLD.recording_mbid IS NOT NEW.recording_mbid
              OR OLD.release_mbid IS NOT NEW.release_mbid
              OR OLD.artist_mbids IS NOT NEW.artist_mbids
              OR OLD.album_artist_mbids IS NOT NEW.album_artist_mbids
              OR OLD.file_size IS NOT NEW.file_size OR OLD.file_mtime_ms IS NOT NEW.file_mtime_ms
              OR OLD.audio_version IS NOT NEW.audio_version
            BEGIN
                UPDATE library_meta SET rev = rev + 1;
                DELETE FROM change_log WHERE entity = 'track' AND entity_id = NEW.id;
                INSERT INTO change_log (rev, entity, entity_id, op)
                    SELECT rev, 'track', NEW.id, 'upsert' FROM library_meta;
            END;",
    )
}

/// v13: listens say where they came from and can be read as a feed, so the
/// desktop and its phones can share one history.
///
/// - `listen_devices` has a row for every device that has recorded a listen,
///   this library's computers included. `install_id` recognises a device that
///   comes back; rows are never deleted, so old listens keep their device.
/// - `listen_events` gains `device_id`, `profile_id` and `seq`, its place in
///   the feed. `library_meta` gains `listen_seq` (the last place handed out),
///   `listen_epoch` (changes when history is cleared, so readers start over)
///   and `default_profile_id`.
/// - `merged_tracks` maps the id of a track that was merged into another to the
///   one kept. A phone that was away still sends plays under the old id.
/// - Triggers give an event the next place when it is inserted or moves to
///   another track. Listens stay out of `change_log`: clients from before this
///   can't read a new entity, and every play would be a catalog change.
///
/// Existing events get places in the order they ended, the default profile, and
/// one device for the computer that recorded them. The first computer to record
/// a listen after this takes that device over and names it.
///
/// Play counts and last played become pure caches, recomputed here from the
/// events. No release counted a play without storing its event.
fn listen_origins_and_feed(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE listen_devices (
            id TEXT PRIMARY KEY NOT NULL,
            kind TEXT NOT NULL,
            name TEXT NOT NULL,
            install_id TEXT UNIQUE
        );
        CREATE TABLE merged_tracks (
            old_id TEXT PRIMARY KEY NOT NULL,
            track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE
        );
        CREATE INDEX idx_merged_tracks_track_id ON merged_tracks(track_id);
        ALTER TABLE library_meta ADD COLUMN listen_seq INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE library_meta ADD COLUMN listen_epoch TEXT NOT NULL DEFAULT '';
        ALTER TABLE library_meta ADD COLUMN default_profile_id TEXT NOT NULL DEFAULT '';
        ALTER TABLE listen_events ADD COLUMN device_id TEXT REFERENCES listen_devices(id);
        ALTER TABLE listen_events ADD COLUMN profile_id TEXT;
        ALTER TABLE listen_events ADD COLUMN seq INTEGER;",
    )?;
    conn.execute(
        "UPDATE library_meta SET listen_epoch = ?1, default_profile_id = ?2",
        params![
            uuid::Uuid::now_v7().to_string(),
            uuid::Uuid::now_v7().to_string()
        ],
    )?;
    conn.execute(
        "INSERT INTO listen_devices (id, kind, name)
         SELECT ?1, 'computer', 'Computer' WHERE EXISTS (SELECT 1 FROM listen_events)",
        [uuid::Uuid::now_v7().to_string()],
    )?;
    conn.execute_batch(
        "UPDATE listen_events SET
            device_id = (SELECT id FROM listen_devices),
            profile_id = (SELECT default_profile_id FROM library_meta),
            seq = ordered.place
        FROM (SELECT id, ROW_NUMBER() OVER (ORDER BY ended_at, id) AS place
              FROM listen_events) AS ordered
        WHERE ordered.id = listen_events.id;
        UPDATE library_meta SET listen_seq = (SELECT COUNT(*) FROM listen_events);
        CREATE UNIQUE INDEX idx_listen_events_seq ON listen_events(seq);

        CREATE TRIGGER listen_events_seq_insert AFTER INSERT ON listen_events
        BEGIN
            UPDATE library_meta SET listen_seq = listen_seq + 1;
            UPDATE listen_events SET seq = (SELECT listen_seq FROM library_meta)
                WHERE id = NEW.id;
        END;
        CREATE TRIGGER listen_events_seq_moved AFTER UPDATE OF track_id ON listen_events
        WHEN OLD.track_id IS NOT NEW.track_id
        BEGIN
            UPDATE library_meta SET listen_seq = listen_seq + 1;
            UPDATE listen_events SET seq = (SELECT listen_seq FROM library_meta)
                WHERE id = NEW.id;
        END;

        UPDATE tracks SET play_count = 0, last_played_at = NULL;
        UPDATE tracks SET play_count = played.plays, last_played_at = played.last
        FROM (SELECT track_id, COUNT(*) AS plays, MAX(ended_at) AS last FROM listen_events
              WHERE completion = 'natural_end' OR listened_seconds >= 30
                 OR (track_duration_seconds > 0
                     AND listened_seconds >= track_duration_seconds * 0.5)
              GROUP BY track_id) AS played
        WHERE played.track_id = tracks.id;",
    )
}

/// The Spiral folder `db::open` recorded for this connection, if any. Spelled
/// out here rather than shared with `sources`, so later changes there can't
/// alter what migration 3 does.
fn migration_spiral_folder(conn: &Connection) -> Result<Option<PathBuf>, rusqlite::Error> {
    let recorded: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM sqlite_temp_master WHERE type = 'table' AND name = 'spiral_folder'",
        [],
        |row| row.get(0),
    )?;
    if !recorded {
        return Ok(None);
    }
    conn.query_row("SELECT path FROM temp.spiral_folder", [], |row| {
        row.get::<_, String>(0)
    })
    .optional()
    .map(|path| path.map(PathBuf::from))
}

/// `path` relative to `root` with `/` separators, comparing as given and with
/// symlinks resolved. `None` when `path` is not inside `root`.
fn migration_relative_path(path: &Path, root: &Path) -> Option<String> {
    let rel = path
        .strip_prefix(root)
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| {
            let root = root.canonicalize().ok()?;
            let path = path.canonicalize().ok()?;
            path.strip_prefix(&root).ok().map(Path::to_path_buf)
        })?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn
    }

    /// artist_images as shipped before the `browse_mode` column was dropped.
    const LEGACY_ARTIST_IMAGES: &str = "CREATE TABLE artist_images (
        artist_key TEXT NOT NULL,
        browse_mode TEXT NOT NULL,
        art_path TEXT NOT NULL,
        PRIMARY KEY (artist_key, browse_mode)
    );";

    fn describe(conn: &Connection) -> Vec<String> {
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let mut out = Vec::new();
        for table in tables {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT name, type, \"notnull\", pk FROM pragma_table_info('{table}') ORDER BY name"
                ))
                .unwrap();
            let cols = stmt
                .query_map([], |r| {
                    Ok(format!(
                        "{table}.{} {} notnull={} pk={}",
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            out.extend(cols);
        }
        out
    }

    /// Apply migrations up to and including `target` (used to build fixtures).
    /// Run migrations up to `target` only, with foreign keys off as `run` has them.
    fn migrate_to(conn: &Connection, target: i64) {
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        apply_pending(conn, schema_version(conn).unwrap(), target).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    }

    fn fixtures_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/db")
    }

    fn table_counts(conn: &Connection) -> Vec<(String, i64)> {
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        tables
            .into_iter()
            .map(|t| {
                let n = conn
                    .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                    .unwrap();
                (t, n)
            })
            .collect()
    }

    fn upsert_artist_image(conn: &Connection, key: &str, path: &str) {
        conn.execute(
            "INSERT INTO artist_images (artist_key, art_path) VALUES (?1, ?2)
             ON CONFLICT(artist_key) DO UPDATE SET art_path = excluded.art_path",
            params![key, path],
        )
        .unwrap();
    }

    #[test]
    fn fresh_database_reaches_latest_version() {
        let conn = mem();
        run(&conn, None).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), latest_version());
    }

    #[test]
    fn run_is_idempotent() {
        let conn = mem();
        run(&conn, None).unwrap();
        let before = describe(&conn);
        run(&conn, None).unwrap();
        assert_eq!(describe(&conn), before);
    }

    #[test]
    fn legacy_artist_images_key_is_rebuilt_and_data_kept() {
        let conn = mem();
        conn.execute_batch(LEGACY_ARTIST_IMAGES).unwrap();
        conn.execute_batch(
            "INSERT INTO artist_images VALUES ('a', 'artist', '/old.png');
             INSERT INTO artist_images VALUES ('a', 'album_artist', '/newer.png');
             INSERT INTO artist_images VALUES ('b', 'artist', '/b.png');",
        )
        .unwrap();

        // v10 replaces `artist_images`; check it as v9 left it.
        migrate_to(&conn, 9);

        let rows: Vec<(String, String)> = conn
            .prepare("SELECT artist_key, art_path FROM artist_images ORDER BY artist_key")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("a".into(), "/newer.png".into()),
                ("b".into(), "/b.png".into())
            ]
        );
        upsert_artist_image(&conn, "a", "/saved.png");
    }

    #[test]
    fn upgraded_legacy_database_matches_fresh_schema() {
        let fresh = mem();
        run(&fresh, None).unwrap();

        let legacy = mem();
        legacy
            .execute_batch(
                "CREATE TABLE tracks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    title TEXT NOT NULL,
                    artist TEXT,
                    album TEXT,
                    album_artist TEXT,
                    track_number INTEGER,
                    disc_number INTEGER,
                    year INTEGER,
                    genre TEXT,
                    duration_seconds REAL,
                    file_path TEXT NOT NULL UNIQUE,
                    art_path TEXT
                );
                CREATE TABLE playlists (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    title TEXT NOT NULL,
                    description TEXT,
                    date_created TEXT NOT NULL,
                    last_used_at TEXT NOT NULL
                );",
            )
            .unwrap();
        legacy.execute_batch(LEGACY_ARTIST_IMAGES).unwrap();
        run(&legacy, None).unwrap();

        // Same columns/keys regardless of upgrade path (column order may differ
        // because upgraded tables gain columns via ALTER TABLE).
        assert_eq!(describe(&legacy), describe(&fresh));
    }

    /// Schema versions from here on get a fixture once a newer version exists:
    /// a snapshot of the database as that version left it, so the migration
    /// out of it is tested against realistic data. Earlier versions were never
    /// released and have none.
    const FIRST_FIXTURE_VERSION: i64 = 2;

    /// Regenerate a fixture: `FIXTURE_VERSION=2 cargo test --lib
    /// generate_db_fixture -- --ignored`. Builds the schema by running
    /// migrations 1..=N, loads `seed/v<N>.sql`, and writes `v<N>.sql`.
    #[test]
    #[ignore = "writes tests/fixtures/db/v<N>.sql; run on demand"]
    fn generate_db_fixture() {
        let version: i64 = std::env::var("FIXTURE_VERSION")
            .expect("set FIXTURE_VERSION=<schema version>")
            .parse()
            .unwrap();
        let seed = std::fs::read_to_string(fixtures_dir().join(format!("seed/v{version}.sql")))
            .unwrap_or_else(|e| panic!("missing seed/v{version}.sql: {e}"));

        let conn = mem();
        migrate_to(&conn, version);
        assert_eq!(schema_version(&conn).unwrap(), version);
        conn.execute_batch(&seed)
            .unwrap_or_else(|e| panic!("seed/v{version}.sql does not fit schema {version}: {e}"));

        let ddl: Vec<String> = conn
            .prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let out = format!(
            "-- Generated fixture for schema version {version}. Do not edit; see \
             docs/contributing/database-migrations.md.\nPRAGMA user_version = {version};\n{};\n{seed}",
            ddl.join(";\n")
        );
        std::fs::write(fixtures_dir().join(format!("v{version}.sql")), out).unwrap();
    }

    /// The fresh schema as `libs/sync` reads it, for its host database tests.
    fn host_schema_fixture() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../libs/sync/tests/fixtures/host_schema.sql")
    }

    const REGENERATE_HOST_SCHEMA: &str =
        "cargo test --lib generate_host_schema_fixture -- --ignored (from apps/desktop/src-tauri)";

    /// The fixture's library id, fixed so the generated file is stable.
    const HOST_SCHEMA_LIBRARY_ID: &str = "018d0000-0000-7000-8000-00000000f1f0";

    /// Every table, index and trigger as `type name: sql`, sorted by type and name.
    fn schema_objects(conn: &Connection) -> Vec<String> {
        conn.prepare(
            "SELECT type || ' ' || name || ': ' || sql FROM sqlite_master
             WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// Regenerate `libs/sync/tests/fixtures/host_schema.sql` after a migration:
    /// `cargo test --lib generate_host_schema_fixture -- --ignored`.
    #[test]
    #[ignore = "writes libs/sync/tests/fixtures/host_schema.sql; run on demand"]
    fn generate_host_schema_fixture() {
        let conn = mem();
        run(&conn, None).unwrap();
        let ddl: Vec<String> = conn
            .prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let version = latest_version();
        let out = format!(
            "-- Generated from the desktop app's fresh schema (version {version}). Do not edit;\n\
             -- regenerate with: {REGENERATE_HOST_SCHEMA}\n\
             PRAGMA user_version = {version};\n{};\n\
             -- The change log triggers read and bump this row's rev.\n\
             INSERT INTO library_meta (id, library_id, rev, listen_epoch, default_profile_id)\n    \
             VALUES (1, '{HOST_SCHEMA_LIBRARY_ID}', 0, 'epoch-1', 'profile-1');\n",
            ddl.join(";\n")
        );
        std::fs::write(host_schema_fixture(), out).unwrap();
    }

    #[test]
    fn host_schema_fixture_matches_fresh_schema() {
        let fresh = mem();
        run(&fresh, None).unwrap();

        let sql = std::fs::read_to_string(host_schema_fixture()).unwrap_or_else(|e| {
            panic!("missing libs/sync/tests/fixtures/host_schema.sql ({e}); run {REGENERATE_HOST_SCHEMA}")
        });
        // SQLite keeps each statement's text, and git may check the file out with CRLF on Windows.
        let sql = sql.replace("\r\n", "\n");
        let fixture = mem();
        fixture.execute_batch(&sql).unwrap();

        let stale = format!(
            "libs/sync/tests/fixtures/host_schema.sql differs from the fresh schema; \
             run {REGENERATE_HOST_SCHEMA}"
        );
        assert_eq!(
            schema_version(&fixture).unwrap(),
            latest_version(),
            "{stale}"
        );
        assert_eq!(describe(&fixture), describe(&fresh), "{stale}");
        // `describe` lists columns only; the triggers are what `libs/sync` tests write through.
        let objects = schema_objects(&fresh);
        assert!(
            objects
                .iter()
                .any(|o| o.starts_with("trigger change_log_tracks_insert:")),
            "schema_objects must cover triggers"
        );
        assert_eq!(schema_objects(&fixture), objects, "{stale}");
        let meta: (i64, i64) = fixture
            .query_row("SELECT COUNT(*), MAX(rev) FROM library_meta", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(meta, (1, 0), "{stale}");
    }

    #[test]
    fn uuid_ids_keeps_every_row_and_link() {
        let conn = mem();
        conn.execute_batch(&std::fs::read_to_string(fixtures_dir().join("v7.sql")).unwrap())
            .unwrap();
        let before = table_counts(&conn);
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        uuid_ids(&conn).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        check_foreign_keys(&conn).unwrap();

        let count = |table: &str| -> i64 { before.iter().find(|(t, _)| t == table).unwrap().1 };
        let after = table_counts(&conn);
        let now = |table: &str| -> i64 { after.iter().find(|(t, _)| t == table).unwrap().1 };
        for table in [
            "tracks",
            "playlists",
            "listen_events",
            "track_lyrics",
            "track_lyrics_attempts",
            "playlist_tracks",
        ] {
            assert_eq!(now(table), count(table), "{table}");
        }

        // Ids are UUIDv7 and still sort by creation time.
        let ids: Vec<String> = conn
            .prepare("SELECT id FROM tracks ORDER BY date_added")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        for id in &ids {
            assert_eq!(uuid::Uuid::parse_str(id).unwrap().get_version_num(), 7);
        }

        // Favourites keeps its order: Song A, Song B, Song C.
        let titles: Vec<String> = conn
            .prepare(
                "SELECT t.title FROM playlist_tracks pt
                 JOIN playlists p ON p.id = pt.playlist_id
                 JOIN tracks t ON t.id = pt.track_id
                 WHERE p.title = 'Favourites' ORDER BY pt.position, pt.track_id",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(titles, ["Song A", "Song B", "Song C"]);

        // The sidebar keeps its order too.
        let playlists: Vec<String> = conn
            .prepare("SELECT title FROM playlists ORDER BY position, id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(playlists, ["Favourites", "Another", "Empty"]);
    }

    #[test]
    fn migration_ids_keep_creation_order_within_a_millisecond() {
        let conn = mem();
        conn.execute_batch(
            "CREATE TABLE src (old_id INTEGER PRIMARY KEY, created TEXT NOT NULL);
             CREATE TEMP TABLE ids (old_id INTEGER PRIMARY KEY, id TEXT NOT NULL);",
        )
        .unwrap();
        // Same millisecond, microseconds out of old-id order; an offset time; a tie.
        let rows = [
            (1, "2026-11-18T21:21:10.926853+00:00"),
            (2, "2026-11-18T21:21:10.926145+00:00"),
            (3, "2026-11-18T21:21:10.926574+00:00"),
            (4, "2026-11-18T22:21:10.926000+01:00"),
            (5, "2026-11-18T21:21:10.927000+00:00"),
            (6, "2026-11-18T21:21:10.927000+00:00"),
        ];
        for (old_id, created) in rows {
            conn.execute("INSERT INTO src VALUES (?1, ?2)", params![old_id, created])
                .unwrap();
        }
        fill_uuid_map(&conn, "ids", "SELECT old_id, created FROM src").unwrap();
        let order: Vec<i64> = conn
            .prepare("SELECT old_id FROM ids ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(order, [4, 2, 3, 1, 5, 6]);

        let id: String = conn
            .query_row("SELECT id FROM ids WHERE old_id = 2", [], |r| r.get(0))
            .unwrap();
        let parsed = uuid::Uuid::parse_str(&id).unwrap();
        assert_eq!(parsed.get_version_num(), 7);
        let (secs, nanos) = parsed.get_timestamp().unwrap().to_unix();
        assert_eq!(
            secs * 1000 + u64::from(nanos / 1_000_000),
            1_795_036_870_926
        );
    }

    #[test]
    fn migration_ids_carry_past_a_full_millisecond() {
        let a = migration_uuid(1_000, 0x0FFF);
        let b = migration_uuid(1_001, 0);
        assert!(a < b);
        assert!(migration_uuid(1_000, 1) > migration_uuid(1_000, 0));
    }

    #[test]
    fn migration_position_keys_sort_in_order() {
        assert_eq!(migration_position_key(0), "a0");
        assert_eq!(migration_position_key(61), "az");
        assert_eq!(migration_position_key(62), "b00");
        let keys: Vec<String> = (0..5000).map(migration_position_key).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }

    #[test]
    fn fixture_exists_for_every_older_schema_version() {
        for version in FIRST_FIXTURE_VERSION..latest_version() {
            assert!(
                fixtures_dir().join(format!("v{version}.sql")).exists(),
                "schema version {version} has a newer version but no fixture. Copy \
                 tests/fixtures/db/seed/v<previous>.sql to seed/v{version}.sql, adjust it for schema {version}, then run: \
                 FIXTURE_VERSION={version} cargo test --lib generate_db_fixture -- --ignored \
                 (see docs/contributing/database-migrations.md)"
            );
        }
    }

    /// Each fixture is a database as an older schema version left it, with its
    /// Spiral folder at `/library`. It must upgrade to the latest schema
    /// without losing rows (beyond what v3 drops on purpose) or drifting from
    /// a fresh database.
    #[test]
    fn every_fixture_upgrades_to_the_fresh_schema_without_data_loss() {
        let mut fixtures: Vec<_> = std::fs::read_dir(fixtures_dir())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "sql"))
            .collect();
        fixtures.sort();

        let fresh = mem();
        run(&fresh, None).unwrap();
        let expected_schema = describe(&fresh);

        for path in fixtures {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let conn = Connection::open_in_memory().unwrap();
            // Dumps list tables in creation order but FKs are off to be safe.
            conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
            conn.execute_batch(&std::fs::read_to_string(&path).unwrap())
                .unwrap_or_else(|e| panic!("{name}: fixture failed to load: {e}"));
            conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
            crate::sources::attach_spiral_folder(&conn, Path::new("/library")).unwrap();

            let from = schema_version(&conn).unwrap();
            assert!(from > 0, "{name}: fixture must set PRAGMA user_version");
            let before = table_counts(&conn);

            // A migration that intentionally changes row counts must adjust
            // this assertion for the versions it affects. v3 adds the `Tracks`
            // source and drops referenced tracks with their rows.
            let mut expected = if from < 3 {
                after_v3(&conn, before)
            } else {
                before
            };
            // v4, v5 and v6 add empty tables.
            if from < 4 {
                expected.push(("track_lyrics_attempts".to_string(), 0));
            }
            if from < 5 {
                expected.push(("genre_settings".to_string(), 0));
            }
            if from < 6 {
                expected.push(("removed_tracks".to_string(), 0));
            }
            // v9 adds the library's one `library_meta` row and an empty log.
            if from < 9 {
                expected.push(("library_meta".to_string(), 1));
                expected.push(("change_log".to_string(), 0));
            }
            // v10 replaces `artist_images` with the artwork registry. The
            // fixtures' art files aren't on disk, so nothing is backfilled, and
            // log rows for the dropped `artist_image` entity go.
            if from < 10 {
                let dropped_log_rows: i64 = if from == 9 {
                    conn.query_row(
                        "SELECT COUNT(*) FROM change_log WHERE entity = 'artist_image'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap()
                } else {
                    0
                };
                expected.retain(|(table, _)| table != "artist_images");
                for (table, n) in &mut expected {
                    if table == "change_log" {
                        *n -= dropped_log_rows;
                    }
                }
                for table in [
                    "artwork",
                    "artwork_file",
                    "track_artwork",
                    "artist_artwork",
                    "playlist_artwork",
                ] {
                    expected.push((table.to_string(), 0));
                }
            }
            // v11 re-keys `artist_artwork`. Only the v10 fixture has rows: five
            // merge into four, and the three moved rows and the merged one log
            // a delete or an upsert per key (five keys).
            if from == 10 {
                for (table, n) in &mut expected {
                    match table.as_str() {
                        "artist_artwork" => *n -= 1,
                        "change_log" => *n += 5,
                        _ => {}
                    }
                }
            }
            // v13 adds one device for the computer that recorded the events there are.
            if from < 13 {
                expected.push(("listen_devices".to_string(), 1));
                expected.push(("merged_tracks".to_string(), 0));
            }
            expected.sort();

            run(&conn, None).unwrap_or_else(|e| panic!("{name}: upgrade failed: {e}"));

            assert_eq!(schema_version(&conn).unwrap(), latest_version(), "{name}");
            assert_eq!(describe(&conn), expected_schema, "{name}: schema drift");
            let integrity: String = conn
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .unwrap();
            assert_eq!(integrity, "ok", "{name}");
            check_foreign_keys(&conn).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(table_counts(&conn), expected, "{name}: rows changed");
        }
    }

    /// `counts` from a v2 database as v3 leaves them: plus the `Tracks` source,
    /// less tracks outside `/library/Tracks` and their play history, playlist
    /// entries and lyrics.
    fn after_v3(conn: &Connection, counts: Vec<(String, i64)>) -> Vec<(String, i64)> {
        const REFERENCED: &str =
            "SELECT id FROM tracks WHERE file_path NOT LIKE '/library/Tracks/%'";
        let dropped = |table: &str| -> i64 {
            let sql = match table {
                "tracks" => format!("SELECT COUNT(*) FROM ({REFERENCED})"),
                "listen_events" | "playlist_tracks" | "track_lyrics" => {
                    format!("SELECT COUNT(*) FROM {table} WHERE track_id IN ({REFERENCED})")
                }
                _ => return 0,
            };
            conn.query_row(&sql, [], |r| r.get(0)).unwrap()
        };
        let mut counts: Vec<(String, i64)> = counts
            .into_iter()
            .map(|(table, n)| {
                let n = n - dropped(&table);
                (table, n)
            })
            .collect();
        counts.push(("sources".to_string(), 1));
        counts.sort();
        counts
    }

    fn rev(conn: &Connection) -> i64 {
        conn.query_row("SELECT rev FROM library_meta", [], |r| r.get(0))
            .unwrap()
    }

    fn log(conn: &Connection) -> Vec<(i64, String, String, String)> {
        conn.prepare("SELECT rev, entity, entity_id, op FROM change_log ORDER BY rev")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// A migrated database with the v8 fixture's rows, foreign keys on.
    fn logged_fixture() -> Connection {
        let conn = load_fixture(8);
        crate::sources::attach_spiral_folder(&conn, Path::new("/library")).unwrap();
        run(&conn, None).unwrap();
        conn
    }

    const TRACK_A: &str = "018d0000-0000-7000-8000-000000000001";
    const TRACK_C: &str = "018d0000-0000-7000-8000-000000000003";
    const PLAYLIST_1: &str = "018d0000-0000-7000-8000-0000000000a1";

    #[test]
    fn library_gets_one_uuid_and_an_empty_log() {
        let conn = logged_fixture();
        let id: String = conn
            .query_row("SELECT library_id FROM library_meta", [], |r| r.get(0))
            .unwrap();
        assert!(uuid::Uuid::parse_str(&id).is_ok());
        assert_eq!(rev(&conn), 0);
        assert!(log(&conn).is_empty());
        // Opening again keeps the same identity.
        run(&conn, None).unwrap();
        let again: String = conn
            .query_row("SELECT library_id FROM library_meta", [], |r| r.get(0))
            .unwrap();
        assert_eq!(id, again);
        assert!(conn
            .execute(
                "INSERT INTO library_meta (id, library_id) VALUES (2, 'x')",
                []
            )
            .is_err());
    }

    #[test]
    fn the_library_meta_row_cannot_be_deleted() {
        let conn = logged_fixture();
        assert!(conn.execute("DELETE FROM library_meta", []).is_err());
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM library_meta", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn catalog_changes_are_logged_with_a_rising_rev() {
        let conn = logged_fixture();
        conn.execute(
            "UPDATE tracks SET title = 'Renamed' WHERE id = ?1",
            [TRACK_A],
        )
        .unwrap();
        conn.execute(
            "UPDATE playlist_tracks SET position = 'a3' WHERE playlist_id = ?1 AND track_id = ?2",
            [PLAYLIST_1, TRACK_C],
        )
        .unwrap();
        assert_eq!(rev(&conn), 2);
        assert_eq!(
            log(&conn),
            vec![
                (1, "track".into(), TRACK_A.into(), "upsert".into()),
                (
                    2,
                    "playlist_track".into(),
                    format!("{PLAYLIST_1}:{TRACK_C}"),
                    "upsert".into()
                ),
            ]
        );
    }

    #[test]
    fn an_entity_keeps_only_its_latest_change() {
        let conn = logged_fixture();
        for title in ["One", "Two", "Three"] {
            conn.execute(
                "UPDATE tracks SET title = ?1 WHERE id = ?2",
                [title, TRACK_A],
            )
            .unwrap();
        }
        assert_eq!(rev(&conn), 3);
        assert_eq!(
            log(&conn),
            vec![(3, "track".into(), TRACK_A.into(), "upsert".into())]
        );
    }

    #[test]
    fn non_catalog_columns_and_events_are_not_logged() {
        let conn = logged_fixture();
        conn.execute(
            "UPDATE tracks SET play_count = 9, last_played_at = 'now', missing_since = 'now',
                    rel_path = 'moved.mp3' WHERE id = ?1",
            [TRACK_A],
        )
        .unwrap();
        conn.execute("UPDATE playlists SET last_used_at = 'now'", [])
            .unwrap();
        // Setting a column to the value it has is not a change.
        conn.execute("UPDATE tracks SET title = title", []).unwrap();
        conn.execute(
            "INSERT INTO listen_events (id, track_id, started_at, ended_at, listened_seconds,
                                        completion)
             VALUES (?1, ?2, 'a', 'b', 1.0, 'completed')",
            ["018d0000-0000-7000-8000-0000000000e9", TRACK_A],
        )
        .unwrap();
        assert_eq!(rev(&conn), 0);
        assert!(log(&conn).is_empty());
    }

    #[test]
    fn deleting_a_track_logs_it_and_what_it_took_with_it() {
        let conn = logged_fixture();
        conn.execute("DELETE FROM tracks WHERE id = ?1", [TRACK_C])
            .unwrap();
        let entries = log(&conn);
        let ops: Vec<_> = entries
            .iter()
            .map(|(_, entity, id, op)| (entity.as_str(), id.as_str(), op.as_str()))
            .collect();
        let entry = format!("{PLAYLIST_1}:{TRACK_C}");
        assert!(ops.contains(&("track", TRACK_C, "delete")));
        assert!(ops.contains(&("playlist_track", entry.as_str(), "delete")));
        assert_eq!(rev(&conn), entries.len() as i64);
    }

    #[test]
    fn a_recreated_entity_replaces_its_tombstone() {
        let conn = logged_fixture();
        conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            [PLAYLIST_1, TRACK_C],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO playlist_tracks (playlist_id, track_id, position) VALUES (?1, ?2, 'a9')",
            [PLAYLIST_1, TRACK_C],
        )
        .unwrap();
        assert_eq!(
            log(&conn),
            vec![(
                2,
                "playlist_track".into(),
                format!("{PLAYLIST_1}:{TRACK_C}"),
                "upsert".into()
            )]
        );
    }

    /// A trigger's column names are only checked when it first fires, so change
    /// every column the log watches and expect an entry each time.
    #[test]
    fn changing_any_logged_column_is_logged() {
        let conn = logged_fixture();
        let columns: &[(&str, &str, &[(&str, &str)])] = &[
            (
                "tracks",
                "id = '018d0000-0000-7000-8000-000000000001'",
                &[
                    ("title", "'t'"),
                    ("artist", "'t'"),
                    ("album", "'t'"),
                    ("album_artist", "'t'"),
                    ("track_number", "7"),
                    ("total_tracks", "7"),
                    ("disc_number", "7"),
                    ("total_discs", "7"),
                    ("year", "1999"),
                    ("genre", "'t'"),
                    ("duration_seconds", "7.5"),
                    ("sample_rate", "7"),
                    ("bitrate", "7"),
                    ("codec", "'t'"),
                    ("rating", "7"),
                    ("recording_mbid", "'t'"),
                    ("release_mbid", "'t'"),
                    ("artist_mbids", "'t'"),
                    ("album_artist_mbids", "'t'"),
                    ("file_size", "7"),
                    ("file_mtime_ms", "7"),
                    ("audio_version", "7"),
                ],
            ),
            (
                "playlists",
                "id = '018d0000-0000-7000-8000-0000000000a1'",
                &[
                    ("title", "'t'"),
                    ("description", "'t'"),
                    ("position", "'t'"),
                    ("image_mode", "'t'"),
                    ("cover_background", "'t'"),
                    ("cover_background_end", "'t'"),
                    ("cover_icon", "'t'"),
                ],
            ),
            (
                "playlist_tracks",
                "track_id = '018d0000-0000-7000-8000-000000000001'",
                &[("position", "'t'")],
            ),
            (
                "track_lyrics",
                "track_id = '018d0000-0000-7000-8000-000000000001'",
                &[
                    ("format", "'t'"),
                    ("source", "'t'"),
                    ("lines_json", "'t'"),
                    ("plain_text", "'t'"),
                ],
            ),
            (
                "track_artwork",
                "track_id = '018d0000-0000-7000-8000-000000000001'",
                &[("artwork_hash", "'h2'")],
            ),
            (
                "artist_artwork",
                "artist_key = 'artist x'",
                &[("artwork_hash", "'h2'")],
            ),
            (
                "playlist_artwork",
                "playlist_id = '018d0000-0000-7000-8000-0000000000a1'",
                &[("artwork_hash", "'h2'")],
            ),
            (
                "genre_settings",
                "genre_key = 'rock'",
                &[
                    ("background_kind", "'theme_solid'"),
                    ("background_start", "'#000000'"),
                    ("background_end", "'#ffffff'"),
                ],
            ),
        ];
        conn.execute_batch(&format!(
            "INSERT INTO artwork (hash, mime, byte_size) VALUES ('h1', 'image/png', 1),
                                                              ('h2', 'image/png', 1);
            INSERT INTO track_artwork VALUES ('{TRACK_A}', 'front', 'h1');
            INSERT INTO artist_artwork VALUES ('artist x', 'portrait', 'h1');
            INSERT INTO playlist_artwork VALUES ('{PLAYLIST_1}', 'cover', 'h1');
            INSERT INTO genre_settings (genre_key, background_kind) VALUES ('rock', 'color');"
        ))
        .unwrap();
        for (table, row, changes) in columns {
            for (column, value) in *changes {
                let before = rev(&conn);
                conn.execute(
                    &format!("UPDATE {table} SET {column} = {value} WHERE {row}"),
                    [],
                )
                .unwrap_or_else(|e| panic!("{table}.{column}: {e}"));
                assert_eq!(rev(&conn), before + 1, "{table}.{column} was not logged");
            }
        }
    }

    fn load_fixture(version: i64) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            &std::fs::read_to_string(fixtures_dir().join(format!("v{version}.sql"))).unwrap(),
        )
        .unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn
    }

    fn sources_rows(conn: &Connection) -> Vec<(i64, String, Option<String>, bool, bool)> {
        conn.prepare(
            "SELECT id, name, root_path, auto_organize, import_target FROM sources ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// Each track's (source, path), by path. Ids are left out: some tests open the library,
    /// which runs every migration, and `uuid_ids` replaces them.
    fn track_locations(conn: &Connection) -> Vec<(i64, String)> {
        conn.prepare("SELECT source_id, rel_path FROM tracks ORDER BY rel_path")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The v2 fixture upgraded with its Spiral folder at `/library`.
    fn upgraded_fixture() -> Connection {
        let conn = load_fixture(2);
        crate::sources::attach_spiral_folder(&conn, Path::new("/library")).unwrap();
        migrate_to(&conn, 3);
        conn
    }

    fn temp_library(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "spiral-migrate-{name}-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(dir.join("Tracks")).unwrap();
        dir
    }

    /// A v2 database file at `<dir>/Library.db` holding the fixture, its
    /// tracks at `paths` by id and any other track removed.
    fn write_v2_library(dir: &Path, paths: &[(i64, &Path)]) -> PathBuf {
        let db_path = dir.join("Library.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(&std::fs::read_to_string(fixtures_dir().join("v2.sql")).unwrap())
            .unwrap();
        let ids: Vec<String> = paths.iter().map(|(id, _)| id.to_string()).collect();
        conn.execute(
            &format!("DELETE FROM tracks WHERE id NOT IN ({})", ids.join(", ")),
            [],
        )
        .unwrap();
        for (id, path) in paths {
            conn.execute(
                "UPDATE tracks SET file_path = ?1 WHERE id = ?2",
                params![path.to_string_lossy(), id],
            )
            .unwrap();
        }
        db_path
    }

    #[test]
    fn v3_moves_tracks_in_the_tracks_folder_to_a_tracks_source() {
        let conn = upgraded_fixture();

        assert_eq!(
            sources_rows(&conn),
            vec![(1, "Tracks".into(), Some("Tracks".into()), true, true)]
        );
        let format: Option<String> = conn
            .query_row("SELECT path_format FROM sources", [], |r| r.get(0))
            .unwrap();
        assert_eq!(format, None);
        assert_eq!(
            track_locations(&conn),
            vec![(1, "Artist Z/Album 3/c.mp3".into()), (1, "d.mp3".into())]
        );

        // Everything else about the rows survived the rebuild.
        type Kept = (String, i64, i64, Option<String>, Option<i64>);
        let kept: Kept = conn
            .query_row(
                "SELECT title, play_count, rating, missing_since, file_size
                 FROM tracks WHERE id = 3",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(kept, ("Song C".into(), 3, 80, None, None));

        // Today's resolver turns them back into the same absolute paths. (Read the rows
        // directly: today's track queries expect the text ids of a later version.)
        let roots = crate::sources::SourceRoots::load(&conn).unwrap();
        let paths: Vec<String> = track_locations(&conn)
            .into_iter()
            .map(|(source_id, rel_path)| roots.resolve(source_id, &rel_path).replace('\\', "/"))
            .collect();
        for expected in [
            "/library/Tracks/Artist Z/Album 3/c.mp3",
            "/library/Tracks/d.mp3",
        ] {
            assert!(
                paths.iter().any(|p| p == expected),
                "{expected} in {paths:?}"
            );
        }

        // Ids of tracks deleted before the rebuild are not reused.
        conn.execute(
            "INSERT INTO tracks (title, rel_path, date_added, source_id)
             VALUES ('New', 'n.mp3', 'now', 1)",
            [],
        )
        .unwrap();
        assert_eq!(conn.last_insert_rowid(), 6);

        // Children still point at their tracks, and deleting cascades.
        conn.execute("DELETE FROM tracks WHERE id = 3", []).unwrap();
        let orphans: i64 = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM track_lyrics WHERE track_id = 3)
                      + (SELECT COUNT(*) FROM listen_events WHERE track_id = 3)
                      + (SELECT COUNT(*) FROM playlist_tracks WHERE track_id = 3)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(orphans, 0);
    }

    #[test]
    fn v3_drops_referenced_tracks_with_their_rows() {
        let conn = upgraded_fixture();

        let ids = |sql: &str| -> Vec<i64> {
            conn.prepare(sql)
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(ids("SELECT id FROM tracks ORDER BY id"), [3, 4]);
        assert_eq!(ids("SELECT track_id FROM track_lyrics"), [3]);
        assert_eq!(ids("SELECT track_id FROM listen_events"), [3]);
        assert_eq!(
            ids("SELECT track_id FROM playlist_tracks WHERE playlist_id = 1"),
            [3]
        );
        assert_eq!(
            ids("SELECT track_id FROM playlist_tracks WHERE playlist_id = 2 ORDER BY position"),
            [3, 4]
        );
        // The playlists themselves stay.
        assert_eq!(ids("SELECT id FROM playlists ORDER BY id"), [1, 2]);
    }

    #[test]
    fn v3_without_a_spiral_folder_drops_every_track() {
        let conn = load_fixture(2);
        run(&conn, None).unwrap();
        assert_eq!(sources_rows(&conn), vec![]);
        assert_eq!(track_locations(&conn), vec![]);
        check_foreign_keys(&conn).unwrap();
    }

    #[test]
    fn v3_sources_need_a_root_and_one_import_target() {
        let conn = upgraded_fixture();
        let add = |root: Option<&str>, import_target: bool| {
            conn.execute(
                "INSERT INTO sources (name, root_path, import_target, created_at)
                 VALUES ('X', ?1, ?2, 'now')",
                params![root, import_target],
            )
        };
        assert!(add(None, false).is_err());
        assert!(add(Some("Tracks"), false).is_err());
        assert!(add(Some("/other"), true).is_err());
        add(Some("/other"), false).unwrap();
        assert!(conn
            .execute("UPDATE sources SET root_path = NULL WHERE id = 1", [])
            .is_err());
    }

    #[test]
    fn a_new_database_has_no_sources() {
        let conn = mem();
        run(&conn, None).unwrap();
        assert_eq!(sources_rows(&conn), vec![]);
    }

    #[test]
    fn v3_upgrades_a_library_on_disk_when_opened() {
        let dir = temp_library("v3");
        let tracks = dir.join("Tracks");
        let inside = tracks.join("Artist Z").join("c.mp3");
        let referenced = dir.join("Elsewhere").join("a.mp3");
        std::fs::create_dir_all(referenced.parent().unwrap()).unwrap();
        std::fs::write(&referenced, b"referenced audio").unwrap();
        let db_path = write_v2_library(&dir, &[(1, &referenced), (3, &inside)]);

        let conn = crate::db::open_library(&db_path).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), latest_version());
        assert!(dir.join("Library.db.bak-v2").is_file());
        assert_eq!(track_locations(&conn), vec![(1, "Artist Z/c.mp3".into())]);
        let id = crate::db::track_id_for_path(&conn, &inside.to_string_lossy())
            .unwrap()
            .unwrap();
        let track = crate::db::get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(Path::new(&track.file_path), inside);
        // The fixture's counter said 3; v13 counts the one play stored.
        assert_eq!(track.play_count, 1);
        assert_eq!(
            std::fs::read(&referenced).unwrap(),
            b"referenced audio",
            "a dropped track's file stays on disk"
        );

        let roots = crate::sources::LibraryRoots::for_library_root(&dir);
        assert_eq!(
            crate::sources::managed_source_id(&conn, &roots).unwrap(),
            Some(1)
        );
        let listed = crate::sources::list_sources(&conn).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            listed[0].root_path,
            Some(tracks.to_string_lossy().into_owned())
        );
        let import = crate::sources::import_target(&conn).unwrap();
        assert_eq!(import.source.map(|s| s.id), Some(1));
        assert!(import.copy_available);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v3_library_with_only_referenced_tracks_gets_tracks_when_opened() {
        let dir = temp_library("v3-referenced");
        let db_path = write_v2_library(&dir, &[(1, Path::new("/music/a.mp3"))]);

        let conn = crate::db::open(&db_path).unwrap();
        assert_eq!(sources_rows(&conn), vec![]);
        drop(conn);

        let conn = crate::db::open_library(&db_path).unwrap();
        assert_eq!(track_locations(&conn), vec![]);
        let sources = sources_rows(&conn);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].1, "Tracks");
        assert!(sources[0].3 && sources[0].4);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn v3_keeps_one_track_for_two_paths_to_the_same_file() {
        let dir = temp_library("v3-symlink");
        let file = dir.join("Tracks").join("c.mp3");
        std::fs::write(&file, b"audio").unwrap();
        let alias = dir.join("Alias");
        std::os::unix::fs::symlink(dir.join("Tracks"), &alias).unwrap();
        let db_path = write_v2_library(&dir, &[(3, &file), (4, &alias.join("c.mp3"))]);

        let conn = crate::db::open(&db_path).unwrap();
        assert_eq!(track_locations(&conn), vec![(1, "c.mp3".into())]);
        check_foreign_keys(&conn).unwrap();
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lyrics_attempts_table_cascades_with_tracks() {
        let conn = mem();
        run(&conn, None).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute_batch(
            "INSERT INTO sources (id, name, root_path, created_at)
               VALUES (1, 'Tracks', '/library/Tracks', '2024-01-01T00:00:00Z');
             INSERT INTO tracks (id, title, source_id, rel_path, date_added)
               VALUES (1, 'A', 1, 'a.mp3', '2024-01-01T00:00:00Z');
             INSERT INTO track_lyrics_attempts (track_id, lrclib_id, applied_at)
               VALUES (1, 42, '2024-01-01T00:00:00Z');
             DELETE FROM tracks WHERE id = 1;",
        )
        .unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM track_lyrics_attempts", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn v7_marks_tracks_with_joined_artists_for_rereading() {
        let conn = mem();
        apply_pending(&conn, 0, 6).unwrap();
        conn.execute_batch(
            "INSERT INTO sources (id, name, root_path, created_at)
               VALUES (1, 'Music', '/music', '2024-01-01T00:00:00Z');
             INSERT INTO tracks (id, title, artist, album_artist, source_id, rel_path,
                                 date_added, file_size, file_mtime_ms)
               VALUES (1, 'Plain', 'A; B', 'A', 1, '1.mp3', '2024-01-01T00:00:00Z', 10, 20),
                      (2, 'Slash', 'A/B', 'A', 1, '2.m4a', '2024-01-01T00:00:00Z', 10, 20),
                      (3, 'Null', 'A' || char(0) || 'B', 'A', 1, '3.mp3',
                       '2024-01-01T00:00:00Z', 10, 20),
                      (4, 'Album', 'A', 'A/B', 1, '4.flac', '2024-01-01T00:00:00Z', NULL, NULL);
             INSERT INTO tracks (id, title, artist, source_id, rel_path, date_added,
                                 file_size, file_mtime_ms, missing_since)
               VALUES (5, 'Gone', 'A/B', 1, '5.m4a', '2024-01-01T00:00:00Z', 10, 20,
                       '2024-01-02T00:00:00Z');",
        )
        .unwrap();

        migrate_to(&conn, 7);

        let stats: Vec<(i64, Option<i64>, Option<i64>)> = conn
            .prepare("SELECT id, file_size, file_mtime_ms FROM tracks ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            stats,
            vec![
                (1, Some(10), Some(20)),
                (2, Some(-1), Some(-1)),
                (3, Some(-1), Some(-1)),
                (4, Some(-1), Some(-1)),
                (5, Some(10), Some(20)),
            ]
        );
    }

    #[test]
    fn artist_artwork_moves_to_grouping_keys() {
        use spiral_grouping::UNKNOWN;
        let conn = mem();
        migrate_to(&conn, 10);
        conn.execute_batch(
            "INSERT INTO sources (id, name, root_path, created_at) VALUES (1, 'M', '/m', 'now');
             INSERT INTO tracks (id, title, artist, album_artist, source_id, rel_path, date_added)
               VALUES ('t1', 'a', 'Björk; Unknown Artist', NULL, 1, 'a', 'now'),
                      ('t2', 'b', 'Sigur Rós', NULL, 1, 'b', 'now');
             INSERT INTO artwork (hash, mime, byte_size)
               VALUES ('h1', 'image/jpeg', 1), ('h2', 'image/jpeg', 1), ('h3', 'image/jpeg', 1),
                      ('h4', 'image/jpeg', 1), ('h5', 'image/jpeg', 1), ('h6', 'image/jpeg', 1);
             -- NFD, padded and doubled whitespace all become 'Björk'; the exact key wins.
             INSERT INTO artist_artwork (artist_key, kind, artwork_hash)
               VALUES ('Bjo' || char(776) || 'rk', 'portrait', 'h1'),
                      ('Björk', 'portrait', 'h2'),
                      (' Björk', 'portrait', 'h3'),
                      -- With no exact key, the lowest old key wins.
                      ('Sigur  Rós', 'portrait', 'h4'),
                      ('Sigur' || char(9) || 'Rós', 'portrait', 'h5'),
                      -- A track credits 'Unknown Artist', so that key is a real artist's.
                      ('Unknown Artist', 'portrait', 'h6'),
                      -- German UI text with no such artist: the unknown placeholder.
                      ('Unbekannter Interpret', 'portrait', 'h1'),
                      -- Nothing left once normalized: dropped.
                      (char(1), 'portrait', 'h2');
             DELETE FROM change_log;",
        )
        .unwrap();

        run(&conn, None).unwrap();

        assert_eq!(
            links(&conn, "artist_artwork", "artist_key"),
            vec![
                (UNKNOWN.to_string(), "portrait".into(), "h1".into()),
                ("Björk".into(), "portrait".into(), "h2".into()),
                ("Sigur Rós".into(), "portrait".into(), "h5".into()),
                ("Unknown Artist".into(), "portrait".into(), "h6".into()),
            ]
        );
        let log: Vec<(String, String)> = conn
            .prepare("SELECT entity_id, op FROM change_log ORDER BY rev")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let mut log_ids: Vec<&str> = log.iter().map(|(id, _)| id.as_str()).collect();
        log_ids.sort();
        // Unchanged keys ('Björk', 'Unknown Artist') log nothing.
        let mut expected = vec![
            format!("{UNKNOWN}:portrait"),
            "\u{1}:portrait".to_string(),
            " Björk:portrait".to_string(),
            "Bjo\u{308}rk:portrait".to_string(),
            "Sigur Rós:portrait".to_string(),
            "Sigur  Rós:portrait".to_string(),
            "Sigur\tRós:portrait".to_string(),
            "Unbekannter Interpret:portrait".to_string(),
        ];
        expected.sort();
        assert_eq!(log_ids, expected);
        for (id, op) in &log {
            let upsert = id == &format!("{UNKNOWN}:portrait") || id == "Sigur Rós:portrait";
            assert_eq!(op, if upsert { "upsert" } else { "delete" }, "{id}");
        }

        // Running the keys through again changes nothing, the UNKNOWN key
        // included, and logs nothing.
        let migrated = links(&conn, "artist_artwork", "artist_key");
        let logged: i64 = conn
            .query_row("SELECT COUNT(*) FROM change_log", [], |r| r.get(0))
            .unwrap();
        artist_artwork_grouping_keys(&conn).unwrap();
        assert_eq!(links(&conn, "artist_artwork", "artist_key"), migrated);
        let logged_again: i64 = conn
            .query_row("SELECT COUNT(*) FROM change_log", [], |r| r.get(0))
            .unwrap();
        assert_eq!(logged_again, logged);
    }

    #[test]
    fn artist_artwork_merge_keeps_the_most_recently_set() {
        let conn = mem();
        migrate_to(&conn, 10);
        // Inserted with the change-log triggers on, so each later row has a
        // higher revision. The padded key was set last and wins over the exact
        // key; a row the log lost counts as oldest.
        conn.execute_batch(
            "INSERT INTO artwork (hash, mime, byte_size)
               VALUES ('h1', 'image/jpeg', 1), ('h2', 'image/jpeg', 1), ('h3', 'image/jpeg', 1),
                      ('h4', 'image/jpeg', 1);
             INSERT INTO artist_artwork (artist_key, kind, artwork_hash)
               VALUES ('Tori Amos', 'portrait', 'h1');
             INSERT INTO artist_artwork (artist_key, kind, artwork_hash)
               VALUES ('Tori  Amos', 'portrait', 'h2');
             INSERT INTO artist_artwork (artist_key, kind, artwork_hash)
               VALUES (' Low', 'portrait', 'h3');
             INSERT INTO artist_artwork (artist_key, kind, artwork_hash)
               VALUES ('Low', 'portrait', 'h4');
             DELETE FROM change_log WHERE entity_id = 'Low:portrait';",
        )
        .unwrap();

        run(&conn, None).unwrap();

        assert_eq!(
            links(&conn, "artist_artwork", "artist_key"),
            vec![
                ("Low".into(), "portrait".into(), "h3".into()),
                ("Tori Amos".into(), "portrait".into(), "h2".into()),
            ]
        );
    }

    #[test]
    fn database_from_newer_app_is_rejected_untouched() {
        let conn = mem();
        conn.execute_batch(&format!("PRAGMA user_version = {}", latest_version() + 1))
            .unwrap();
        let err = run(&conn, None).unwrap_err().to_string();
        assert!(err.contains("update Spiral"), "{err}");
        assert!(!table_exists(&conn, "tracks").unwrap());
    }

    #[test]
    fn failed_migration_rolls_back_and_keeps_previous_version() {
        let conn = mem();
        migrate_to(&conn, 1);
        // Break v2's precondition: a view named like its scratch table makes
        // the rebuild fail after it has already dropped nothing yet.
        conn.execute_batch("DROP TABLE artist_images;").unwrap();
        conn.execute_batch(LEGACY_ARTIST_IMAGES).unwrap();
        conn.execute_batch("INSERT INTO artist_images VALUES ('a', 'artist', '/a.png');")
            .unwrap();
        conn.execute_batch("CREATE TABLE artist_images_new (x INTEGER);")
            .unwrap();

        assert!(run(&conn, None).is_err());
        assert_eq!(schema_version(&conn).unwrap(), 1);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM artist_images", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn existing_file_database_is_backed_up_before_migrating() {
        let dir = std::env::temp_dir().join(format!("spiral-migrate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Library.db");
        let _ = std::fs::remove_file(dir.join("Library.db.bak-v0"));
        let _ = std::fs::remove_file(&path);

        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(LEGACY_ARTIST_IMAGES).unwrap();
        conn.execute_batch("CREATE TABLE tracks (id INTEGER PRIMARY KEY, title TEXT NOT NULL, file_path TEXT NOT NULL UNIQUE, date_added TEXT NOT NULL);
                            CREATE TABLE playlists (id INTEGER PRIMARY KEY, title TEXT NOT NULL, description TEXT, date_created TEXT NOT NULL, last_used_at TEXT NOT NULL);").unwrap();
        run(&conn, Some(&path)).unwrap();

        let backup = Connection::open(dir.join("Library.db.bak-v0")).unwrap();
        assert!(table_columns(&backup, "artist_images")
            .unwrap()
            .contains(&"browse_mode".to_string()));
        drop(backup);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn png(width: u32, height: u32, shade: u8) -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            width,
            height,
            image::Rgb([shade, shade, shade]),
        ))
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
        out
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn sha(bytes: &[u8]) -> String {
        v10_hash(bytes)
    }

    fn links(conn: &Connection, table: &str, key: &str) -> Vec<(String, String, String)> {
        conn.prepare(&format!(
            "SELECT {key}, kind, artwork_hash FROM {table} ORDER BY {key}, kind"
        ))
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    fn files(conn: &Connection) -> Vec<(String, String)> {
        conn.prepare("SELECT rel_path, hash FROM artwork_file ORDER BY rel_path")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    const TRACK_B: &str = "018d0000-0000-7000-8000-000000000002";
    const TRACK_F: &str = "018d0000-0000-7000-8000-000000000007";
    const PLAYLIST_2: &str = "018d0000-0000-7000-8000-0000000000a2";

    /// The v9 fixture with art on disk in a temp Spiral folder: album 1 has a
    /// front and an override, `Artist X/Unknown Album` has the same front as
    /// album 1, track C's art is cached outside the folder, and artist x and
    /// playlist 2 have images.
    #[test]
    fn v10_backfills_the_art_each_entity_shows() {
        let root = temp_library("v10-backfill");
        let outside = root.with_extension("app-data");
        let front = png(4, 3, 10);
        let override_art = png(2, 2, 20);
        let cached = png(5, 5, 30);
        let portrait = png(6, 6, 40);
        let cover = png(3, 3, 50);
        let album1 = root.join("Artwork/albums/Artist X/Album 1");
        write(&album1.join("front.png"), &front);
        write(&album1.join("02 - Song B - front.jpg"), &override_art);
        // Tracks E and F: album artist X, no album.
        write(
            &root.join("Artwork/albums/Artist X/Unknown Album/front.png"),
            &front,
        );
        write(&outside.join("c.png"), &cached);
        write(
            &root.join("Artwork/artists/artist x/portrait.png"),
            &portrait,
        );
        write(
            &root.join(format!("Artwork/playlists/{PLAYLIST_2}-Another.png")),
            &cover,
        );
        // Album 3 already has a front, so C's cached art becomes an override.
        let album3 = root.join("Artwork/albums/Artist Z/Album 3");
        write(&album3.join("front.jpg"), &png(1, 1, 60));

        let conn = load_fixture(9);
        conn.execute(
            "UPDATE tracks SET art_path = ?1 WHERE id = ?2",
            params![outside.join("c.png").to_string_lossy(), TRACK_C],
        )
        .unwrap();
        crate::sources::attach_spiral_folder(&conn, &root).unwrap();
        run(&conn, None).unwrap();

        let (front_hash, override_hash) = (sha(&front), sha(&override_art));
        assert_eq!(
            links(&conn, "track_artwork", "track_id"),
            vec![
                (TRACK_A.into(), "front".into(), front_hash.clone()),
                (TRACK_B.into(), "front".into(), override_hash.clone()),
                (TRACK_C.into(), "front".into(), sha(&cached)),
                // D is on Artist Z's Unknown Album, which has no art.
                (
                    "018d0000-0000-7000-8000-000000000006".into(),
                    "front".into(),
                    front_hash.clone()
                ),
                (TRACK_F.into(), "front".into(), front_hash.clone()),
            ]
        );
        assert_eq!(
            links(&conn, "artist_artwork", "artist_key"),
            vec![("artist x".into(), "portrait".into(), sha(&portrait))]
        );
        assert_eq!(
            links(&conn, "playlist_artwork", "playlist_id"),
            vec![(PLAYLIST_2.into(), "cover".into(), sha(&cover))]
        );
        // One image, two files: each album keeps its own front.
        let copy = "Artwork/albums/Artist Z/Album 3/00 - Song C - front.png";
        assert_eq!(
            files(&conn),
            vec![
                (
                    "Artwork/albums/Artist X/Album 1/02 - Song B - front.jpg".into(),
                    override_hash
                ),
                (
                    "Artwork/albums/Artist X/Album 1/front.png".into(),
                    front_hash.clone()
                ),
                (
                    "Artwork/albums/Artist X/Unknown Album/front.png".into(),
                    front_hash.clone()
                ),
                (copy.into(), sha(&cached)),
                (
                    "Artwork/artists/artist x/portrait.png".into(),
                    sha(&portrait)
                ),
                (
                    format!("Artwork/playlists/{PLAYLIST_2}-Another.png"),
                    sha(&cover)
                ),
            ]
        );
        assert_eq!(std::fs::read(root.join(copy)).unwrap(), cached);
        let (mime, width, height, size): (String, i64, i64, i64) = conn
            .query_row(
                "SELECT mime, width, height, byte_size FROM artwork WHERE hash = ?1",
                [&front_hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (mime.as_str(), width, height, size),
            ("image/png", 4, 3, front.len() as i64)
        );
        // Album 3's own front shows on no track, so it isn't recorded: only
        // art in use is backfilled.
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM artwork", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            5
        );
        let stat: (i64, i64) = conn
            .query_row(
                "SELECT size, mtime_ms FROM artwork_file WHERE rel_path = ?1",
                [copy],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let meta = std::fs::metadata(root.join(copy)).unwrap();
        assert_eq!(stat.0, meta.len() as i64);
        assert!(stat.1 > 0);

        // The backfill isn't logged (rev 4 is this test pointing C at its
        // cache under v9); the dropped entity's rows are gone.
        assert_eq!(rev(&conn), 4);
        assert_eq!(
            log(&conn)
                .into_iter()
                .map(|(_, entity, _, _)| entity)
                .collect::<Vec<_>>(),
            vec!["track", "playlist_track", "track"]
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn v10_without_a_spiral_folder_links_nothing() {
        let conn = load_fixture(9);
        run(&conn, None).unwrap();
        for table in ["artwork", "artwork_file", "track_artwork", "artist_artwork"] {
            let n: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "{table}");
        }
        assert!(!table_exists(&conn, "artist_images").unwrap());
        assert!(!table_columns(&conn, "tracks")
            .unwrap()
            .contains(&"art_path".to_string()));
        assert!(!table_columns(&conn, "playlists")
            .unwrap()
            .contains(&"custom_image_path".to_string()));
    }

    #[test]
    fn genre_settings_changes_are_logged() {
        let conn = logged_fixture();
        conn.execute(
            "INSERT INTO genre_settings (genre_key, background_kind) VALUES ('jazz', 'color')",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE genre_settings SET background_start = '#123456' WHERE genre_key = 'jazz'",
            [],
        )
        .unwrap();
        assert_eq!(
            log(&conn),
            vec![(2, "genre_setting".into(), "jazz".into(), "upsert".into())]
        );
        conn.execute("DELETE FROM genre_settings WHERE genre_key = 'jazz'", [])
            .unwrap();
        assert_eq!(
            log(&conn),
            vec![(3, "genre_setting".into(), "jazz".into(), "delete".into())]
        );
    }

    #[test]
    fn deleting_a_track_or_playlist_drops_its_art_links_with_tombstones() {
        let conn = logged_fixture();
        conn.execute_batch(&format!(
            "INSERT INTO artwork (hash, mime, byte_size) VALUES ('h', 'image/png', 1);
            INSERT INTO track_artwork VALUES ('{TRACK_C}', 'front', 'h');
            INSERT INTO playlist_artwork VALUES ('{PLAYLIST_1}', 'cover', 'h');"
        ))
        .unwrap();
        conn.execute("DELETE FROM tracks WHERE id = ?1", [TRACK_C])
            .unwrap();
        conn.execute("DELETE FROM playlists WHERE id = ?1", [PLAYLIST_1])
            .unwrap();
        let ops: Vec<(String, String, String)> = log(&conn)
            .into_iter()
            .map(|(_, entity, id, op)| (entity, id, op))
            .collect();
        for expected in [
            ("track_artwork", format!("{TRACK_C}:front")),
            ("playlist_artwork", format!("{PLAYLIST_1}:cover")),
        ] {
            assert!(
                ops.contains(&(expected.0.into(), expected.1.clone(), "delete".into())),
                "{expected:?} in {ops:?}"
            );
        }
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM track_artwork", [], |r| r
                .get::<_, i64>(0))
                .unwrap()
                + conn
                    .query_row("SELECT COUNT(*) FROM playlist_artwork", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
            0
        );
    }

    #[test]
    fn existing_tracks_start_at_audio_version_1_and_a_bump_is_logged() {
        let conn = load_fixture(11);
        let tracks: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
            .unwrap();
        assert!(tracks > 0);
        run(&conn, None).unwrap();
        let at_1: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM tracks WHERE audio_version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(at_1, tracks);

        let rev = |conn: &Connection| -> i64 {
            conn.query_row("SELECT rev FROM library_meta", [], |r| r.get(0))
                .unwrap()
        };
        let before = rev(&conn);
        conn.execute(
            "UPDATE tracks SET audio_version = audio_version + 1 WHERE id = ?1",
            [TRACK_A],
        )
        .unwrap();
        assert_eq!(rev(&conn), before + 1);
        let logged: String = conn
            .query_row(
                "SELECT entity_id FROM change_log WHERE rev = ?1 AND entity = 'track'",
                [before + 1],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(logged, TRACK_A);

        // Columns the trigger always logged still are.
        conn.execute(
            "UPDATE tracks SET title = 'Renamed' WHERE id = ?1",
            [TRACK_A],
        )
        .unwrap();
        assert_eq!(rev(&conn), before + 2);
    }

    #[test]
    fn listens_get_an_origin_a_place_and_recomputed_counters() {
        let conn = load_fixture(12);
        // Song C: two stored plays against a counter of 3. A moment's skip doesn't count.
        conn.execute_batch(&format!(
            "INSERT INTO listen_events (id, track_id, started_at, ended_at, listened_seconds,
                                        track_duration_seconds, completion)
             VALUES ('018d0000-0000-7000-8000-0000000000e0', '{TRACK_C}', '2024-01-02T10:00:00Z',
                     '2024-01-02T10:00:05Z', 5.0, 180.0, 'skipped');"
        ))
        .unwrap();
        let rev = |conn: &Connection| -> i64 {
            conn.query_row("SELECT rev FROM library_meta", [], |r| r.get(0))
                .unwrap()
        };
        let before = rev(&conn);
        run(&conn, None).unwrap();

        let events: Vec<(String, i64)> = conn
            .prepare("SELECT id, seq FROM listen_events ORDER BY seq")
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.map(|(id, seq)| (id[34..].to_string(), seq)).unwrap())
            .collect();
        assert_eq!(
            events,
            [
                ("e0".into(), 1),
                ("e1".into(), 2),
                ("e2".into(), 3),
                ("e3".into(), 4)
            ]
        );
        let stamped: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM listen_events e, library_meta m, listen_devices d
                 WHERE e.device_id = d.id AND e.profile_id = m.default_profile_id
                   AND m.default_profile_id != '' AND m.listen_epoch != '' AND m.listen_seq = 4
                   AND d.install_id IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stamped, 4);
        let counters = |track: &str| -> (i64, Option<String>) {
            conn.query_row(
                "SELECT play_count, last_played_at FROM tracks WHERE id = ?1",
                [track],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(counters(TRACK_A), (1, Some("2024-01-03T10:03:00Z".into())));
        assert_eq!(counters(TRACK_C), (2, Some("2024-01-10T10:01:00Z".into())));
        assert_eq!(rev(&conn), before, "no catalog change");
    }

    #[test]
    fn a_new_library_has_no_listening_device_yet() {
        let conn = mem();
        run(&conn, None).unwrap();
        let devices: i64 = conn
            .query_row("SELECT COUNT(*) FROM listen_devices", [], |r| r.get(0))
            .unwrap();
        assert_eq!(devices, 0);
    }
}
