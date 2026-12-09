//! The bindings' API, called from Rust as a client would call it.

use serde_json::json;
use spiral_core::{
    is_unknown, unknown_key_part, ArtistMode, ChangesOutcome, HostState, Replica, ReplicaObserver,
    ReplicaUpdate, SnapshotReason, SpiralError, SyncAction, SyncCursor, SyncEntity,
};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const SNAPSHOT: &str = include_str!("fixtures/snapshot.json");
const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn open() -> (TempDir, Arc<Replica>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replica.db");
    let replica = Replica::open(path.to_str().unwrap().to_owned()).unwrap();
    (dir, replica)
}

fn synced() -> (TempDir, Arc<Replica>) {
    let (dir, replica) = open();
    replica
        .apply_snapshot_json(SNAPSHOT.as_bytes().to_vec())
        .unwrap();
    (dir, replica)
}

fn album_key(title: &str, artist: &str) -> String {
    format!("{title}\u{0}{artist}")
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

fn changes(since: u64, rev: u64, changes: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "type": "changes",
        "library_id": "lib-1",
        "since": since,
        "rev": rev,
        "changes": changes,
    }))
    .unwrap()
}

#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<ReplicaUpdate>>>);

impl ReplicaObserver for Heard {
    fn replica_changed(&self, update: ReplicaUpdate) {
        self.0.lock().unwrap().push(update);
    }
}

#[test]
fn a_snapshot_reads_back_as_albums_artists_tracks_and_playlists() {
    let (_dir, replica) = synced();
    let unknown = unknown_key_part();
    assert!(is_unknown(unknown.clone()));
    assert!(!is_unknown("unknown".into()));

    let albums = replica.albums().unwrap();
    let keys: Vec<&str> = albums.iter().map(|a| a.key.as_str()).collect();
    // Sorted by key: the placeholder starts with U+0001, before any letter.
    assert_eq!(
        keys,
        [
            album_key(&unknown, &unknown),
            album_key("Homogenic", "Björk"),
            album_key("Selmasongs", "Björk"),
        ]
    );
    let mystery = &albums[0];
    assert_eq!(
        (mystery.title.as_deref(), mystery.artist.as_deref()),
        (None, None)
    );
    assert_eq!(mystery.artist_key, unknown);
    let homogenic = &albums[1];
    assert_eq!(homogenic.title.as_deref(), Some("Homogenic"));
    assert_eq!(homogenic.artist.as_deref(), Some("Björk"));
    assert_eq!(homogenic.year, Some(1997));
    // Disc 2 last; the cover two tracks share beats the bonus track's own.
    assert_eq!(homogenic.track_ids, ids(&["t1", "t2", "t3"]));
    assert_eq!(homogenic.front_artwork.as_deref(), Some(HASH_A));
    assert_eq!(albums[2].front_artwork, None);

    let discography = replica.artists(ArtistMode::Discography).unwrap();
    let names: Vec<Option<&str>> = discography.iter().map(|a| a.name.as_deref()).collect();
    assert_eq!(names, [None, Some("Björk")]);
    assert_eq!(discography[1].track_ids, ids(&["t1", "t2", "t3", "t4"]));
    assert_eq!(
        discography[1].album_keys,
        [
            album_key("Homogenic", "Björk"),
            album_key("Selmasongs", "Björk")
        ]
    );

    let performers = replica.artists(ArtistMode::Performers).unwrap();
    let keys: Vec<&str> = performers.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, [unknown.as_str(), "Björk", "Thom Yorke"]);
    assert_eq!(performers[2].track_ids, ids(&["t4"]));

    let tracks = replica.tracks().unwrap();
    assert_eq!(tracks.len(), 5);
    let duet = tracks.iter().find(|t| t.id == "t4").unwrap();
    assert_eq!(duet.album_key, album_key("Selmasongs", "Björk"));
    assert_eq!(duet.album_artist_key, "Björk");
    assert_eq!(duet.performer_keys, ["Björk", "Thom Yorke"]);
    assert_eq!(duet.front_artwork, None);
    let bonus = tracks.iter().find(|t| t.id == "t3").unwrap();
    assert_eq!(bonus.front_artwork.as_deref(), Some(HASH_B));

    let playlists = replica.playlists().unwrap();
    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].title, "Mix");
    assert_eq!(playlists[0].track_ids, ids(&["t4", "t1"]));
}

#[test]
fn artist_tracks_sort_by_album_then_album_order() {
    let (_dir, replica) = synced();
    // A track numbered before Intro on an album that sorts first.
    let update = replica
        .apply_changes_json(changes(
            5,
            6,
            json!([{
                "op": "upsert", "rev": 6,
                "record": {
                    "entity": "track", "id": "t0", "title": "Zzz", "artist": "Björk",
                    "album": "Debut", "track_number": 9, "date_added": "2024-01-01T00:00:00Z",
                    "artist_mbids": [], "album_artist_mbids": [],
                    "audio_version": "1"
                }
            }]),
        ))
        .unwrap();
    assert!(matches!(update, ChangesOutcome::Applied { .. }));
    let discography = replica.artists(ArtistMode::Discography).unwrap();
    assert_eq!(
        discography[1].track_ids,
        ids(&["t0", "t1", "t2", "t3", "t4"])
    );
}

#[test]
fn same_titled_albums_of_one_performer_stay_apart() {
    let (_dir, replica) = synced();
    let track = |id: &str, album: &str, album_artist: &str, number: i64| {
        json!({
            "op": "upsert", "rev": 6,
            "record": {
                "entity": "track", "id": id, "title": id, "artist": "Guest",
                "album": album, "album_artist": album_artist, "track_number": number,
                "date_added": "2024-01-01T00:00:00Z",
                "artist_mbids": [], "album_artist_mbids": [],
                    "audio_version": "1"
            }
        })
    };
    replica
        .apply_changes_json(changes(
            5,
            6,
            json!([
                track("g1", "Hits", "B", 1),
                track("g2", "Hits", "A", 2),
                track("g3", "Hits", "A", 1),
                track("g4", "Alpha", "Z", 1),
                track("g5", "Hits", "B", 2),
            ]),
        ))
        .unwrap();
    let performers = replica.artists(ArtistMode::Performers).unwrap();
    let guest = performers.iter().find(|a| a.key == "Guest").unwrap();
    assert_eq!(guest.track_ids, ids(&["g4", "g3", "g2", "g1", "g5"]));
    assert_eq!(
        guest.album_keys,
        [
            album_key("Alpha", "Z"),
            album_key("Hits", "A"),
            album_key("Hits", "B")
        ]
    );
}

#[test]
fn changes_move_the_cursor_and_regroup() {
    let (_dir, replica) = synced();
    let at = |rev| SyncCursor {
        library_id: "lib-1".into(),
        rev,
    };
    assert_eq!(replica.cursor().unwrap(), Some(at(5)));
    let host = |rev| HostState {
        library_id: "lib-1".into(),
        rev,
        oldest_rev: 0,
    };
    assert_eq!(replica.plan(host(5)).unwrap(), SyncAction::UpToDate);
    assert_eq!(
        replica.plan(host(7)).unwrap(),
        SyncAction::FetchChanges { since: 5 }
    );

    let outcome = replica
        .apply_changes_json(changes(
            5,
            7,
            json!([
                { "op": "delete", "rev": 6, "key": { "entity": "track", "id": "t5" } },
                { "op": "delete", "rev": 7,
                  "key": { "entity": "track_artwork", "owner": "t1", "kind": "front" } },
            ]),
        ))
        .unwrap();
    let ChangesOutcome::Applied { update } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(update.cursor, at(7));
    assert_eq!(
        update.entities,
        [SyncEntity::Track, SyncEntity::TrackArtwork]
    );
    assert!(!update.replaced);
    assert_eq!(replica.cursor().unwrap(), Some(at(7)));

    let albums = replica.albums().unwrap();
    assert_eq!(albums.len(), 2, "the unknown album went with its track");
    // One track each now: ties go to the first in album order.
    assert_eq!(albums[0].front_artwork.as_deref(), Some(HASH_A));
}

#[test]
fn changes_that_do_not_continue_the_cursor_need_a_snapshot() {
    let (_dir, replica) = open();
    // Never synced.
    assert_eq!(
        replica
            .plan(HostState {
                library_id: "lib-1".into(),
                rev: 5,
                oldest_rev: 0,
            })
            .unwrap(),
        SyncAction::Snapshot {
            reason: SnapshotReason::NeverSynced
        }
    );
    assert_eq!(
        replica
            .apply_changes_json(changes(0, 1, json!([])))
            .unwrap(),
        ChangesOutcome::NeedsSnapshot {
            reason: SnapshotReason::CursorMismatch
        }
    );

    replica
        .apply_snapshot_json(SNAPSHOT.as_bytes().to_vec())
        .unwrap();
    // A gap after the cursor.
    assert_eq!(
        replica
            .apply_changes_json(changes(4, 9, json!([])))
            .unwrap(),
        ChangesOutcome::NeedsSnapshot {
            reason: SnapshotReason::CursorMismatch
        }
    );
    // The host's own answer.
    let resnapshot = serde_json::to_vec(&json!({
        "type": "resnapshot",
        "reason": "compacted",
        "host": { "library_id": "lib-1", "rev": 9, "oldest_rev": 8 },
    }))
    .unwrap();
    assert_eq!(
        replica.apply_changes_json(resnapshot).unwrap(),
        ChangesOutcome::NeedsSnapshot {
            reason: SnapshotReason::Compacted
        }
    );
    assert_eq!(replica.cursor().unwrap().unwrap().rev, 5, "nothing written");
}

#[test]
fn bad_input_is_an_error_not_a_panic() {
    let (dir, replica) = synced();
    assert!(matches!(
        replica.apply_snapshot_json(b"{".to_vec()),
        Err(SpiralError::InvalidResponse { .. })
    ));
    assert!(matches!(
        replica.apply_changes_json(changes(5, 4, json!([]))),
        Err(SpiralError::BackwardsChangeSet { since: 5, rev: 4 })
    ));
    // A directory is not a database file.
    assert!(matches!(
        Replica::open(dir.path().to_str().unwrap().to_owned()),
        Err(SpiralError::Database { .. })
    ));
    assert_eq!(replica.cursor().unwrap().unwrap().rev, 5);
}

#[test]
fn the_observer_hears_committed_writes_and_may_read() {
    let (_dir, replica) = open();
    let heard = Heard::default();
    replica.set_observer(Some(Box::new(heard.clone())));

    // An observer that reads the replica from inside the call doesn't
    // deadlock: it runs after the replica is unlocked.
    struct Reader(Arc<Replica>, Arc<Mutex<Vec<usize>>>);
    impl ReplicaObserver for Reader {
        fn replica_changed(&self, _: ReplicaUpdate) {
            self.1.lock().unwrap().push(self.0.albums().unwrap().len());
        }
    }

    replica
        .apply_snapshot_json(SNAPSHOT.as_bytes().to_vec())
        .unwrap();
    // Nothing new: not heard. A refused set: not heard.
    replica
        .apply_changes_json(changes(5, 5, json!([])))
        .unwrap();
    replica
        .apply_changes_json(changes(3, 5, json!([])))
        .unwrap();
    let _ = replica.apply_snapshot_json(b"nope".to_vec());

    let updates = heard.0.lock().unwrap().clone();
    assert_eq!(updates.len(), 1);
    assert!(updates[0].replaced);
    assert_eq!(updates[0].entities.len(), 8);

    let counts = Arc::new(Mutex::new(Vec::new()));
    replica.set_observer(Some(Box::new(Reader(replica.clone(), counts.clone()))));
    replica
        .apply_changes_json(changes(
            5,
            6,
            json!([{ "op": "delete", "rev": 6, "key": { "entity": "track", "id": "t5" } }]),
        ))
        .unwrap();
    assert_eq!(*counts.lock().unwrap(), [2]);

    // Removing the observer stops the calls; the reader's Arc cycle goes too.
    replica.set_observer(None);
    replica
        .apply_changes_json(changes(6, 7, json!([])))
        .unwrap();
    assert_eq!(counts.lock().unwrap().len(), 1);
}

#[test]
fn concurrent_applies_with_a_reading_observer_finish() {
    // One apply's observer reads while another apply is waiting its turn: the
    // read must not wait behind that apply.
    struct Reader(std::sync::Weak<Replica>);
    impl ReplicaObserver for Reader {
        fn replica_changed(&self, _: ReplicaUpdate) {
            std::thread::sleep(std::time::Duration::from_millis(2));
            if let Some(replica) = self.0.upgrade() {
                replica.albums().unwrap();
            }
        }
    }

    let (_dir, replica) = synced();
    replica.set_observer(Some(Box::new(Reader(Arc::downgrade(&replica)))));
    let (done, finished) = std::sync::mpsc::channel();
    let snapshots = {
        let replica = replica.clone();
        let done = done.clone();
        std::thread::spawn(move || {
            for _ in 0..30 {
                replica
                    .apply_snapshot_json(SNAPSHOT.as_bytes().to_vec())
                    .unwrap();
            }
            done.send(()).unwrap();
        })
    };
    let changes = {
        let replica = replica.clone();
        std::thread::spawn(move || {
            for i in 0..30 {
                let rev = replica.cursor().unwrap().unwrap().rev;
                // A snapshot may land in between: then it needs a snapshot.
                replica
                    .apply_changes_json(changes(
                        rev,
                        rev + 1,
                        json!([{ "op": "delete", "rev": rev + 1,
                                 "key": { "entity": "track", "id": format!("t{}", i % 5 + 1) } }]),
                    ))
                    .unwrap();
            }
            done.send(()).unwrap();
        })
    };
    for _ in 0..2 {
        finished
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("applies deadlocked");
    }
    snapshots.join().unwrap();
    changes.join().unwrap();
}

#[test]
fn applies_from_many_threads_take_turns() {
    let (_dir, replica) = synced();
    let heard = Heard::default();
    replica.set_observer(Some(Box::new(heard.clone())));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let replica = replica.clone();
            std::thread::spawn(move || {
                for _ in 0..10 {
                    replica.albums().unwrap();
                    replica
                        .apply_snapshot_json(SNAPSHOT.as_bytes().to_vec())
                        .unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(heard.0.lock().unwrap().len(), 80);
    assert_eq!(replica.albums().unwrap().len(), 3);
}

#[test]
fn artists_carry_their_portrait_in_both_modes() {
    let (_dir, replica) = synced();
    let portrait = json!({
        "entity": "artist_artwork", "owner": "Björk", "kind": "portrait",
        "artwork": { "hash": HASH_B, "mime": "image/jpeg", "width": 600, "height": 600,
                     "byte_size": 1 }
    });
    let outcome = replica
        .apply_changes_json(changes(
            5,
            6,
            json!([{ "op": "upsert", "rev": 6, "record": portrait }]),
        ))
        .unwrap();
    let ChangesOutcome::Applied { update } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(update.entities, [SyncEntity::ArtistArtwork]);

    for mode in [ArtistMode::Discography, ArtistMode::Performers] {
        let artists = replica.artists(mode).unwrap();
        let bjork = artists.iter().find(|a| a.key == "Björk").unwrap();
        assert_eq!(bjork.portrait.as_deref(), Some(HASH_B), "{mode:?}");
        assert!(
            artists
                .iter()
                .filter(|a| a.key != "Björk")
                .all(|a| a.portrait.is_none()),
            "{mode:?}"
        );
    }

    replica
        .apply_changes_json(changes(
            6,
            7,
            json!([{ "op": "delete", "rev": 7,
                     "key": { "entity": "artist_artwork", "owner": "Björk", "kind": "portrait" } }]),
        ))
        .unwrap();
    let artists = replica.artists(ArtistMode::Discography).unwrap();
    assert!(artists.iter().all(|a| a.portrait.is_none()));
}

#[test]
fn artwork_hashes_name_each_shown_image_once() {
    let (_dir, replica) = synced();
    assert_eq!(replica.artwork_hashes().unwrap(), [HASH_A, HASH_B]);
    let link = |entity: &str, owner: &str, kind: &str, hash: &str| {
        json!({ "op": "upsert", "rev": 6, "record": {
            "entity": entity, "owner": owner, "kind": kind,
            "artwork": { "hash": hash, "mime": "image/jpeg", "byte_size": 1 }
        }})
    };
    let hash_c = "c".repeat(64);
    let hash_d = "d".repeat(64);
    let hash_e = "e".repeat(64);
    replica
        .apply_changes_json(changes(
            5,
            6,
            json!([
                link("artist_artwork", "Björk", "portrait", &hash_c),
                link("artist_artwork", "Björk", "banner", &hash_d),
                link("track_artwork", "t2", "back", &hash_d),
                link("playlist_artwork", "p1", "cover", &hash_e),
            ]),
        ))
        .unwrap();
    assert_eq!(
        replica.artwork_hashes().unwrap(),
        [HASH_A.to_owned(), HASH_B.to_owned(), hash_c, hash_e],
        "only fronts, portraits and playlist covers"
    );
}

#[test]
fn playlists_carry_their_cover() {
    let (_dir, replica) = synced();
    assert_eq!(replica.playlists().unwrap()[0].cover, None);
    let cover = |kind: &str, hash: &str, rev: u64| {
        json!({ "op": "upsert", "rev": rev, "record": {
            "entity": "playlist_artwork", "owner": "p1", "kind": kind,
            "artwork": { "hash": hash, "mime": "image/png", "byte_size": 1 }
        }})
    };
    let outcome = replica
        .apply_changes_json(changes(
            5,
            7,
            json!([cover("cover", HASH_B, 6), cover("thumbnail", HASH_A, 7)]),
        ))
        .unwrap();
    let ChangesOutcome::Applied { update } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(update.entities, [SyncEntity::PlaylistArtwork]);
    assert_eq!(
        replica.playlists().unwrap()[0].cover.as_deref(),
        Some(HASH_B),
        "only the cover kind"
    );
}
