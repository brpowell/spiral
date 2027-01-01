//! Feeds a client replica real snapshots and change sets, read from a host
//! database built from the desktop schema (`fixtures/host_schema.sql`).

use rusqlite::{Connection, OpenFlags};
use spiral_sync::host_db::{read_changes, read_host_state, read_snapshot};
use spiral_sync::replica::{ChangesOutcome, Replica, ReplicaError, ReplicaUpdate, SCHEMA_VERSION};
use spiral_sync::{
    Change, ChangeSet, ChangesResponse, Entity, HostState, LibraryId, Record, ResnapshotReason,
    Rev, Snapshot, SyncAction, SyncCursor,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const SCHEMA: &str = include_str!("fixtures/host_schema.sql");
const LIBRARY_ID: &str = "018d0000-0000-7000-8000-00000000f1f0";

const TRACK_A: &str = "018d0000-0000-7000-8000-000000000001";
const TRACK_B: &str = "018d0000-0000-7000-8000-000000000002";
const PLAYLIST_1: &str = "018d0000-0000-7000-8000-0000000000a1";
const PLAYLIST_2: &str = "018d0000-0000-7000-8000-0000000000a2";
const ARTIST_KEY: &str = "ac/dc: live";
const HASH_1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const HASH_2: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const MBID: &str = "550e8400-e29b-41d4-a716-446655440000";

/// A host library, written through the desktop schema's change log triggers.
struct Host(Connection);

impl Host {
    /// Two tracks, a playlist with both, lyrics, art of every kind and a
    /// genre setting.
    fn seeded() -> Host {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        let host = Host(conn);
        host.run(&format!(
            "INSERT INTO sources (id, name, root_path, created_at)
                 VALUES (1, 'Music', '/music', '2024-01-01T00:00:00Z');
             INSERT INTO artwork (hash, mime, width, height, byte_size) VALUES
                 ('{HASH_1}', 'image/jpeg', 600, 600, 1234),
                 ('{HASH_2}', 'image/png', NULL, NULL, 99);
             INSERT INTO tracks (id, title, source_id, rel_path, date_added)
                 VALUES ('{TRACK_A}', 'Untitled', 1, 'a.mp3', '2024-01-01T00:00:00Z');
             {track_b}
             INSERT INTO playlists (id, title, date_created, last_used_at, position)
                 VALUES ('{PLAYLIST_1}', 'Mix', '2024-02-01T00:00:00Z',
                         '2024-02-02T00:00:00Z', 'a0');
             INSERT INTO playlist_tracks (playlist_id, track_id, position) VALUES
                 ('{PLAYLIST_1}', '{TRACK_B}', 'a1'),
                 ('{PLAYLIST_1}', '{TRACK_A}', 'a0');
             INSERT INTO track_lyrics (track_id, format, source, lines_json, plain_text,
                                       updated_at)
                 VALUES ('{TRACK_B}', 'plain', 'lrclib', '[]', 'Back in black', '2024-03-01');
             INSERT INTO track_artwork (track_id, kind, artwork_hash)
                 VALUES ('{TRACK_B}', 'front', '{HASH_1}');
             INSERT INTO artist_artwork (artist_key, kind, artwork_hash)
                 VALUES ('{ARTIST_KEY}', 'portrait', '{HASH_2}');
             INSERT INTO playlist_artwork (playlist_id, kind, artwork_hash)
                 VALUES ('{PLAYLIST_1}', 'cover', '{HASH_2}');
             INSERT INTO genre_settings (genre_key, background_kind, background_start)
                 VALUES ('rock', 'color', '#ff0000');",
            track_b = insert_track_b()
        ));
        host
    }

    fn run(&self, sql: &str) {
        self.0.execute_batch(sql).unwrap();
    }

    fn state(&self) -> HostState {
        read_host_state(&self.0).unwrap()
    }

    fn snapshot(&self) -> Snapshot {
        read_snapshot(&self.0).unwrap()
    }

    fn changes(&self, client: &SyncCursor) -> ChangesResponse {
        read_changes(&self.0, client).unwrap()
    }

    fn changes_since(&self, since: Rev) -> ChangeSet {
        match self.changes(&cursor(since)) {
            ChangesResponse::Changes(set) => set,
            other => panic!("expected changes, got {other:?}"),
        }
    }
}

fn insert_track_b() -> String {
    format!(
        "INSERT INTO tracks (id, title, artist, album, album_artist, track_number, year, genre,
                             duration_seconds, codec, source_id, rel_path, date_added,
                             recording_mbid, artist_mbids, album_artist_mbids, file_size,
                             file_mtime_ms)
             VALUES ('{TRACK_B}', 'Back in Black', 'AC/DC', 'Back in Black', 'AC/DC', 6, 1980,
                     'Rock', 255.5, 'flac', 1, 'b.flac', '2024-01-02T00:00:00Z', '{MBID}',
                     '[\"{MBID}\"]', '[]', 100, 200);"
    )
}

fn cursor(rev: Rev) -> SyncCursor {
    SyncCursor {
        library_id: LibraryId::new(LIBRARY_ID),
        rev,
    }
}

/// A replica in its own temporary directory.
struct Client {
    dir: TempDir,
    replica: Replica,
    /// Every update the listener heard.
    heard: Arc<Mutex<Vec<ReplicaUpdate>>>,
}

impl Client {
    fn new() -> Client {
        let dir = tempfile::tempdir().unwrap();
        let mut replica = Replica::open(dir.path().join("replica.db")).unwrap();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let log = heard.clone();
        replica.set_listener(Some(Arc::new(move |update: &ReplicaUpdate| {
            log.lock().unwrap().push(update.clone())
        })));
        Client {
            dir,
            replica,
            heard,
        }
    }

    /// A client that has applied `host`'s current snapshot.
    fn synced_to(host: &Host) -> Client {
        let mut client = Client::new();
        client.replica.apply_snapshot(&host.snapshot()).unwrap();
        client.heard.lock().unwrap().clear();
        client
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("replica.db")
    }

    fn contents(&self) -> Snapshot {
        self.replica.read_snapshot().unwrap().unwrap()
    }

    /// Fetches and applies the host's changes since the replica's cursor.
    fn sync(&mut self, host: &Host) -> ReplicaUpdate {
        let cursor = self.replica.cursor().unwrap().unwrap();
        match self.replica.apply_changes_response(&host.changes(&cursor)) {
            Ok(ChangesOutcome::Applied(update)) => update,
            other => panic!("expected the changes to apply, got {other:?}"),
        }
    }

    fn heard(&self) -> Vec<ReplicaUpdate> {
        self.heard.lock().unwrap().clone()
    }
}

#[test]
fn snapshot_then_changes_equals_a_fresh_snapshot() {
    let host = Host::seeded();
    let mut client = Client::synced_to(&host);
    assert_eq!(client.contents(), host.snapshot());

    // Edits, deletes with cascades, a new playlist whose entry carries a lower
    // rev than the playlist, art link changes, and a genre swap.
    host.run(&format!(
        "UPDATE tracks SET title = 'Untitled (live)', year = 2001 WHERE id = '{TRACK_A}';
         DELETE FROM tracks WHERE id = '{TRACK_B}';
         INSERT INTO playlists (id, title, date_created, last_used_at, position)
             VALUES ('{PLAYLIST_2}', 'New', '2024-04-01T00:00:00Z', '2024-04-01T00:00:00Z', 'a1');
         INSERT INTO playlist_tracks (playlist_id, track_id, position)
             VALUES ('{PLAYLIST_2}', '{TRACK_A}', 'a0');
         UPDATE playlists SET title = 'Renamed', description = 'd' WHERE id = '{PLAYLIST_2}';
         UPDATE playlist_tracks SET position = 'b0'
             WHERE playlist_id = '{PLAYLIST_1}' AND track_id = '{TRACK_A}';
         UPDATE artist_artwork SET artwork_hash = '{HASH_1}' WHERE artist_key = '{ARTIST_KEY}';
         INSERT INTO playlist_artwork (playlist_id, kind, artwork_hash)
             VALUES ('{PLAYLIST_2}', 'cover', '{HASH_1}');
         DELETE FROM genre_settings WHERE genre_key = 'rock';
         INSERT INTO genre_settings (genre_key, background_kind, background_start,
                                     background_end)
             VALUES ('jazz', 'theme_solid', 'a', 'b');"
    ));
    let update = client.sync(&host);
    assert_eq!(client.contents(), host.snapshot());
    assert_eq!(update.cursor, cursor(host.state().rev));
    assert_eq!(update.entities, Entity::ALL.to_vec());
    assert!(!update.replaced);

    // Bring back what was deleted, drop a playlist, add lyrics.
    host.run(&format!(
        "{track_b}
         INSERT INTO playlist_tracks (playlist_id, track_id, position)
             VALUES ('{PLAYLIST_2}', '{TRACK_B}', 'a1');
         INSERT INTO track_artwork (track_id, kind, artwork_hash)
             VALUES ('{TRACK_B}', 'front', '{HASH_2}');
         INSERT INTO genre_settings (genre_key) VALUES ('rock');
         DELETE FROM playlists WHERE id = '{PLAYLIST_1}';
         INSERT INTO track_lyrics (track_id, format, lines_json, plain_text, updated_at)
             VALUES ('{TRACK_A}', 'synced', '[{{\"t\":0}}]', 'la', '2024-05-01');",
        track_b = insert_track_b()
    ));
    client.sync(&host);
    assert_eq!(client.contents(), host.snapshot());

    // Both syncs land where a client starting now would.
    let fresh = Client::synced_to(&host);
    assert_eq!(client.contents(), fresh.contents());
}

#[test]
fn deleted_records_go_and_come_back() {
    let host = Host::seeded();
    let mut client = Client::synced_to(&host);

    host.run(&format!(
        "DELETE FROM genre_settings WHERE genre_key = 'rock';
         DELETE FROM track_artwork WHERE track_id = '{TRACK_B}';
         DELETE FROM playlist_tracks WHERE track_id = '{TRACK_B}';"
    ));
    let update = client.sync(&host);
    assert_eq!(
        update.entities,
        vec![
            Entity::PlaylistTrack,
            Entity::TrackArtwork,
            Entity::GenreSetting
        ]
    );
    let held = client.contents();
    assert!(held.genre_settings.is_empty());
    assert!(held.track_artwork.is_empty());
    assert_eq!(held.playlist_tracks.len(), 1);

    // Deleted and added again within one set: it arrives as an upsert.
    host.run(&format!(
        "INSERT INTO genre_settings (genre_key, background_kind) VALUES ('rock', 'color');
         INSERT INTO track_artwork (track_id, kind, artwork_hash)
             VALUES ('{TRACK_B}', 'front', '{HASH_2}');
         DELETE FROM track_artwork WHERE track_id = '{TRACK_B}';
         INSERT INTO track_artwork (track_id, kind, artwork_hash)
             VALUES ('{TRACK_B}', 'front', '{HASH_1}');
         INSERT INTO playlist_tracks (playlist_id, track_id, position)
             VALUES ('{PLAYLIST_1}', '{TRACK_B}', 'z9');"
    ));
    client.sync(&host);
    let held = client.contents();
    assert_eq!(held, host.snapshot());
    assert_eq!(
        held.genre_settings[0].background_kind.as_deref(),
        Some("color")
    );
    assert_eq!(held.track_artwork[0].artwork.hash, HASH_1);
    assert_eq!(held.track_artwork[0].artwork.width, Some(600));
    assert!(held
        .playlist_tracks
        .iter()
        .any(|pt| pt.track_id == TRACK_B && pt.position == "z9"));
}

#[test]
fn a_child_before_its_parent_applies() {
    let host = Host::seeded();
    let mut client = Client::synced_to(&host);
    host.run(&format!(
        "INSERT INTO playlists (id, title, date_created, last_used_at, position)
             VALUES ('{PLAYLIST_2}', 'New', '2024-04-01T00:00:00Z', '2024-04-01T00:00:00Z', 'a1');
         INSERT INTO playlist_tracks (playlist_id, track_id, position)
             VALUES ('{PLAYLIST_2}', '{TRACK_A}', 'a0');
         INSERT INTO playlist_artwork (playlist_id, kind, artwork_hash)
             VALUES ('{PLAYLIST_2}', 'cover', '{HASH_1}');
         UPDATE playlists SET title = 'Renamed' WHERE id = '{PLAYLIST_2}';"
    ));
    let since = client.replica.cursor().unwrap().unwrap().rev;
    let set = host.changes_since(since);
    // The entry and the cover come before the playlist they belong to.
    let entities: Vec<Entity> = set.changes.iter().map(|c| c.key().entity()).collect();
    assert_eq!(
        entities,
        vec![
            Entity::PlaylistTrack,
            Entity::PlaylistArtwork,
            Entity::Playlist
        ]
    );

    client.replica.apply_changes(&set).unwrap();
    let held = client.contents();
    assert_eq!(held, host.snapshot());
    assert!(held
        .playlists
        .iter()
        .any(|p| p.id == PLAYLIST_2 && p.title == "Renamed"));
}

#[test]
fn a_set_that_does_not_continue_the_cursor_writes_nothing() {
    let host = Host::seeded();
    let mut client = Client::synced_to(&host);
    let held = client.contents();
    host.run(&format!(
        "UPDATE tracks SET title = 'x' WHERE id = '{TRACK_A}';
         UPDATE tracks SET title = 'y' WHERE id = '{TRACK_B}';"
    ));
    let at = held.rev;
    let set = host.changes_since(at);

    let other_library = ChangeSet {
        library_id: LibraryId::new("018d0000-0000-7000-8000-00000000beef"),
        ..set.clone()
    };
    // Starts before the replica's rev, or after it (it would skip a change).
    let earlier = host.changes_since(Rev(at.0 - 1));
    let later = host.changes_since(Rev(at.0 + 1));

    for bad in [&other_library, &earlier, &later] {
        let err = client.replica.apply_changes(bad).unwrap_err();
        assert!(err.needs_snapshot(), "{err:?}");
        match &err {
            ReplicaError::CursorMismatch {
                replica,
                library_id,
                since,
            } => {
                assert_eq!(replica.as_ref(), Some(&cursor(at)));
                assert_eq!((library_id, *since), (&bad.library_id, bad.since));
            }
            other => panic!("expected a cursor mismatch, got {other:?}"),
        }
        assert!(err.to_string().contains("take a snapshot"), "{err}");
        assert_eq!(client.contents(), held);
    }

    // A set that goes backwards is refused before anything is read.
    let backwards = ChangeSet {
        rev: Rev(at.0 - 1),
        since: at,
        ..set.clone()
    };
    assert!(matches!(
        client.replica.apply_changes(&backwards),
        Err(ReplicaError::BackwardsChangeSet { .. })
    ));
    assert_eq!(client.contents(), held);
    assert!(client.heard().is_empty());

    // The right set still applies afterwards.
    client.replica.apply_changes(&set).unwrap();
    assert_eq!(client.contents(), host.snapshot());
}

#[test]
fn a_replica_that_never_synced_takes_a_snapshot() {
    let host = Host::seeded();
    let mut client = Client::new();
    assert_eq!(client.replica.cursor().unwrap(), None);
    assert_eq!(client.replica.read_snapshot().unwrap(), None);
    assert_eq!(
        client.replica.plan(&host.state()).unwrap(),
        SyncAction::Resnapshot {
            reason: ResnapshotReason::NeverSynced
        }
    );
    let err = client
        .replica
        .apply_changes(&host.changes_since(Rev::ZERO))
        .unwrap_err();
    assert!(matches!(
        err,
        ReplicaError::CursorMismatch { replica: None, .. }
    ));
    assert_eq!(client.replica.cursor().unwrap(), None);
    assert!(client.heard().is_empty());
}

#[test]
fn the_plan_follows_the_cursor() {
    let host = Host::seeded();
    let mut client = Client::synced_to(&host);
    assert_eq!(
        client.replica.plan(&host.state()).unwrap(),
        SyncAction::UpToDate
    );
    let at = host.state().rev;
    host.run("DELETE FROM genre_settings;");
    assert_eq!(
        client.replica.plan(&host.state()).unwrap(),
        SyncAction::FetchChanges { since: at }
    );
    client.sync(&host);
    assert_eq!(
        client.replica.plan(&host.state()).unwrap(),
        SyncAction::UpToDate
    );
}

#[test]
fn a_replica_ahead_of_a_restored_host_resnapshots() {
    // The host is restored from a copy taken before its last changes.
    let restored = Host::seeded();
    let host = Host::seeded();
    host.run(&format!(
        "UPDATE tracks SET title = 'later' WHERE id = '{TRACK_A}';
         DELETE FROM genre_settings;"
    ));
    let mut client = Client::synced_to(&host);
    let ahead = client.replica.cursor().unwrap().unwrap();
    let held = client.contents();

    assert_eq!(
        client.replica.plan(&restored.state()).unwrap(),
        SyncAction::Resnapshot {
            reason: ResnapshotReason::ClientAhead
        }
    );
    // Asking anyway gets told to resnapshot, which writes nothing.
    assert_eq!(
        client
            .replica
            .apply_changes_response(&restored.changes(&ahead))
            .unwrap(),
        ChangesOutcome::Resnapshot(ResnapshotReason::ClientAhead)
    );
    // A set from the restored host's own rev doesn't continue the replica.
    let set = restored.changes_since(restored.state().rev);
    assert!(client
        .replica
        .apply_changes(&set)
        .unwrap_err()
        .needs_snapshot());
    assert_eq!(client.contents(), held);
    assert!(client.heard().is_empty());

    // Its snapshot takes the replica back to the restored rev.
    client.replica.apply_snapshot(&restored.snapshot()).unwrap();
    assert_eq!(client.contents(), restored.snapshot());
    assert!(client.replica.cursor().unwrap().unwrap().rev < ahead.rev);
}

#[test]
fn a_snapshot_of_another_library_replaces_everything() {
    let host = Host::seeded();
    let mut client = Client::synced_to(&host);
    let mut other = host.snapshot();
    other.library_id = LibraryId::new("018d0000-0000-7000-8000-00000000beef");
    other.rev = Rev(3);
    other.tracks.truncate(1);
    other.genre_settings.clear();
    client.replica.apply_snapshot(&other).unwrap();
    assert_eq!(client.contents(), other);
    assert_eq!(
        client.replica.plan(&host.state()).unwrap(),
        SyncAction::Resnapshot {
            reason: ResnapshotReason::DifferentLibrary
        }
    );
}

#[test]
fn the_listener_hears_each_committed_apply_once() {
    let host = Host::seeded();
    let mut client = Client::new();

    let snapshot = host.snapshot();
    let update = client.replica.apply_snapshot(&snapshot).unwrap();
    assert_eq!(
        client.heard(),
        vec![ReplicaUpdate {
            cursor: snapshot.cursor(),
            entities: Entity::ALL.to_vec(),
            replaced: true,
        }]
    );
    assert_eq!(client.heard()[0], update);

    // Up to date: nothing written, nothing heard.
    let update = client.sync(&host);
    assert!(update.entities.is_empty());
    assert_eq!(client.heard().len(), 1);

    host.run(&format!(
        "UPDATE tracks SET title = 'x' WHERE id = '{TRACK_A}';
         UPDATE tracks SET title = 'y' WHERE id = '{TRACK_B}';
         UPDATE genre_settings SET background_end = '#000000';"
    ));
    let update = client.sync(&host);
    assert_eq!(update.entities, vec![Entity::Track, Entity::GenreSetting]);
    assert_eq!(client.heard().len(), 2);
    assert_eq!(client.heard()[1], update);

    // A failed apply is not heard.
    host.run("DELETE FROM genre_settings;");
    let mut set = host.changes_since(Rev::ZERO);
    assert!(client.replica.apply_changes(&set).is_err());
    set.since = update.cursor.rev;
    set.rev = Rev(u64::MAX);
    assert!(client.replica.apply_changes(&set).is_err());
    assert_eq!(client.heard().len(), 2);

    // Nor is anything once the listener is removed.
    client.replica.set_listener(None);
    client.sync(&host);
    assert_eq!(client.heard().len(), 2);
}

#[test]
fn an_apply_that_fails_partway_rolls_back() {
    let host = Host::seeded();
    let mut client = Client::synced_to(&host);
    let held = client.contents();
    host.run(&format!(
        "DELETE FROM tracks WHERE id = '{TRACK_B}';
         UPDATE tracks SET title = 'x' WHERE id = '{TRACK_A}';"
    ));
    let mut set = host.changes_since(held.rev);
    assert!(set.changes.len() > 2);
    // Every change applies, then the cursor can't be stored.
    set.rev = Rev(u64::MAX);
    let err = client.replica.apply_changes(&set).unwrap_err();
    assert!(
        matches!(err, ReplicaError::RevOutOfRange(Rev(u64::MAX))),
        "{err:?}"
    );
    assert!(!err.needs_snapshot());
    assert_eq!(client.contents(), held);
    assert!(client.heard().is_empty());

    let mut snapshot = host.snapshot();
    snapshot.rev = Rev(u64::MAX);
    assert!(matches!(
        client.replica.apply_snapshot(&snapshot),
        Err(ReplicaError::RevOutOfRange(_))
    ));
    assert_eq!(client.contents(), held);
}

#[test]
fn json_bodies_apply_as_the_host_sends_them() {
    let host = Host::seeded();
    let mut client = Client::new();
    let body = serde_json::to_vec(&host.snapshot()).unwrap();
    client.replica.apply_snapshot_json(&body).unwrap();
    assert_eq!(client.contents(), host.snapshot());

    host.run(&format!(
        "UPDATE tracks SET title = 'x' WHERE id = '{TRACK_A}';"
    ));
    let held = client.replica.cursor().unwrap().unwrap();
    let body = serde_json::to_vec(&host.changes(&held)).unwrap();
    match client.replica.apply_changes_json(&body).unwrap() {
        ChangesOutcome::Applied(update) => assert_eq!(update.entities, vec![Entity::Track]),
        other => panic!("expected applied changes, got {other:?}"),
    }
    assert_eq!(client.contents(), host.snapshot());

    let other = SyncCursor {
        library_id: LibraryId::new("018d0000-0000-7000-8000-00000000beef"),
        rev: Rev(1),
    };
    let body = serde_json::to_vec(&host.changes(&other)).unwrap();
    assert_eq!(
        client.replica.apply_changes_json(&body).unwrap(),
        ChangesOutcome::Resnapshot(ResnapshotReason::DifferentLibrary)
    );

    let err = client
        .replica
        .apply_changes_json(b"{\"type\":")
        .unwrap_err();
    assert!(matches!(err, ReplicaError::Json(_)), "{err:?}");
    assert!(matches!(
        client.replica.apply_snapshot_json(b"[]"),
        Err(ReplicaError::Json(_))
    ));
    assert_eq!(client.contents(), host.snapshot());
}

#[test]
fn a_read_only_reader_sees_whole_applies_only() {
    let host = Host::seeded();
    let mut client = Client::synced_to(&host);
    let reader = Connection::open_with_flags(
        client.path(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    let mode: String = reader
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    let version: i64 = reader
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert!(reader.execute("DELETE FROM tracks", []).is_err());

    let read = |conn: &Connection| -> (i64, i64) {
        conn.query_row(
            "SELECT (SELECT rev FROM sync_cursor), (SELECT count(*) FROM tracks)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    let before = read(&reader);
    assert_eq!(before.1, 2);

    // A read transaction open across an apply keeps its view, and doesn't
    // block the apply.
    reader.execute_batch("BEGIN").unwrap();
    assert_eq!(read(&reader), before);
    host.run(&format!("DELETE FROM tracks WHERE id = '{TRACK_B}';"));
    let update = client.sync(&host);
    assert_eq!(read(&reader), before);
    reader.execute_batch("COMMIT").unwrap();

    let after = read(&reader);
    assert_eq!(after, (update.cursor.rev.0 as i64, 1));
    // MBID lists are JSON arrays.
    let mbids: String = reader
        .query_row(
            "SELECT artist_mbids FROM tracks WHERE id = ?1",
            [TRACK_A],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(mbids, "[]");
}

#[test]
fn a_replica_reopens_with_its_cursor_and_rows() {
    let host = Host::seeded();
    let client = Client::synced_to(&host);
    let held = client.contents();
    let path = client.path();
    let Client { dir, replica, .. } = client;
    drop(replica);

    let reopened = Replica::open(&path).unwrap();
    // The one-table readers read what the whole-replica one does.
    assert_eq!(reopened.read_tracks().unwrap(), held.tracks);
    assert_eq!(reopened.read_playlists().unwrap(), held.playlists);
    assert_eq!(
        reopened.read_playlist_tracks().unwrap(),
        held.playlist_tracks
    );
    assert_eq!(reopened.read_track_artwork().unwrap(), held.track_artwork);
    assert_eq!(reopened.read_snapshot().unwrap(), Some(held));
    drop(reopened);

    // A file from a newer app is refused, not migrated or read.
    {
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
    }
    let err = Replica::open(&path).unwrap_err();
    assert!(
        matches!(err, ReplicaError::UnsupportedSchema { version } if version == SCHEMA_VERSION + 1),
        "{err:?}"
    );
    drop(dir);
}

#[test]
fn upserts_carry_every_field() {
    let host = Host::seeded();
    let mut client = Client::synced_to(&host);
    host.run(&format!(
        "UPDATE tracks SET total_tracks = 10, disc_number = 1, total_discs = 2, sample_rate = 44100,
                bitrate = 900, release_mbid = 'r', album_artist_mbids = '[\"{MBID}\", \"b\"]',
                file_size = 7, file_mtime_ms = 8
             WHERE id = '{TRACK_B}';
         UPDATE playlists SET image_mode = 'custom', cover_background = '#111',
                cover_background_end = '#222', cover_icon = 'star'
             WHERE id = '{PLAYLIST_1}';
         UPDATE track_lyrics SET format = 'synced', source = NULL WHERE track_id = '{TRACK_B}';"
    ));
    let set = host.changes_since(client.contents().rev);
    assert!(set
        .changes
        .iter()
        .all(|c| matches!(c, Change::Upsert { .. })));
    client.replica.apply_changes(&set).unwrap();
    let held = client.contents();
    assert_eq!(held, host.snapshot());
    let Some(Change::Upsert {
        record: Record::Track(b),
        ..
    }) = set.changes.first()
    else {
        panic!("expected the track first");
    };
    assert_eq!(b.album_artist_mbids, vec![MBID.to_string(), "b".into()]);
    assert_eq!(held.tracks[1], *b);
}

#[test]
fn the_audio_version_survives_snapshots_and_changes() {
    let host = Host::seeded();
    host.run(&format!(
        "UPDATE tracks SET audio_version = 5 WHERE id = '{TRACK_B}';"
    ));
    let mut client = Client::synced_to(&host);
    let audio_versions = |client: &Client| -> Vec<String> {
        client
            .replica
            .read_tracks()
            .unwrap()
            .into_iter()
            .map(|t| t.audio_version)
            .collect()
    };
    // Tracks are in id order: A, then B.
    assert_eq!(audio_versions(&client), ["1", "5"]);

    host.run(&format!(
        "UPDATE tracks SET audio_version = 6 WHERE id = '{TRACK_B}';"
    ));
    client.sync(&host);
    assert_eq!(audio_versions(&client), ["1", "6"]);
    assert_eq!(client.contents(), host.snapshot());
}

#[test]
fn a_replica_from_before_audio_versions_takes_a_snapshot() {
    let host = Host::seeded();
    let client = Client::synced_to(&host);
    let path = client.path();
    let Client { dir, replica, .. } = client;
    drop(replica);
    // Put the file back as schema version 1 left it: synced, no audio versions.
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE tracks DROP COLUMN audio_version;
             DROP TABLE held_files;
             DROP TABLE held_reported;
             DROP TABLE download_state;
             DROP TABLE plan_outbox;
             DROP TABLE listen_events;
             DROP TABLE listen_devices;
             DROP TABLE listen_state;
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }

    let reopened = Replica::open(&path).unwrap();
    assert_eq!(reopened.cursor().unwrap(), None);
    assert_eq!(
        reopened.plan(&host.state()).unwrap(),
        SyncAction::Resnapshot {
            reason: ResnapshotReason::NeverSynced
        }
    );
    // Rows stay readable until the snapshot replaces them.
    let tracks = reopened.read_tracks().unwrap();
    assert_eq!(tracks.len(), 2);
    assert!(tracks.iter().all(|t| t.audio_version.is_empty()));
    drop(reopened);
    drop(dir);
}
