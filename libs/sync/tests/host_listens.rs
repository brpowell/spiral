//! The listening history of a host: merging uploads and reading the feed.

use rusqlite::{params, Connection};
use spiral_sync::host_listens::{merge_listens, read_listens_page, ListeningDevice, Merged};
use spiral_sync::{LibraryId, ListenUpload, ListensPage, ListensQuery, NewListen};

const SCHEMA: &str = include_str!("fixtures/host_schema.sql");
const LIBRARY: &str = "018d0000-0000-7000-8000-00000000f1f0";
const TRACK_A: &str = "018d0000-0000-7000-8000-00000000000a";
const TRACK_B: &str = "018d0000-0000-7000-8000-00000000000b";
/// 2026-07-20T00:00:00Z.
const NOW: i64 = 1_784_505_600_000;

fn host() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO sources (id, name, root_path, created_at) VALUES (1, 'M', '/m', 'now');
         INSERT INTO tracks (id, title, source_id, rel_path, date_added) VALUES
            ('{TRACK_A}', 'A', 1, 'a.mp3', 'now'), ('{TRACK_B}', 'B', 1, 'b.mp3', 'now');"
    ))
    .unwrap();
    conn
}

fn phone(name: &str) -> ListeningDevice {
    ListeningDevice {
        install_id: format!("install-{name}"),
        kind: "phone".into(),
        name: name.into(),
    }
}

fn id(n: u32) -> String {
    format!("018d0000-0000-7000-9000-{n:012x}")
}

fn play(n: u32, track: &str, ended_at: &str) -> NewListen {
    NewListen {
        id: id(n),
        track_id: track.into(),
        started_at: "2026-07-13T12:00:00.000Z".into(),
        ended_at: ended_at.into(),
        listened_seconds: 180.0,
        track_duration_seconds: Some(180.0),
        completion: "natural_end".into(),
    }
}

fn upload(listens: Vec<NewListen>) -> ListenUpload {
    ListenUpload {
        library_id: LibraryId::new(LIBRARY),
        listens,
    }
}

fn merge(conn: &Connection, name: &str, listens: Vec<NewListen>) -> Vec<String> {
    match merge_listens(conn, &phone(name), &upload(listens), NOW).unwrap() {
        Merged::Tracks(tracks) => tracks,
        Merged::WrongLibrary => panic!("wrong library"),
    }
}

fn counters(conn: &Connection, track: &str) -> (i64, Option<String>) {
    conn.query_row(
        "SELECT play_count, last_played_at FROM tracks WHERE id = ?1",
        [track],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn page(conn: &Connection, epoch: Option<&str>, after: u64, size: usize) -> ListensPage {
    let query = ListensQuery {
        epoch: epoch.map(Into::into),
        after,
        last: None,
    };
    read_listens_page(conn, &query, true, size).unwrap()
}

fn ids(page: &ListensPage) -> Vec<&str> {
    page.listens.iter().map(|l| l.id.as_str()).collect()
}

#[test]
fn an_upload_sent_again_changes_nothing() {
    let conn = host();
    let listens = vec![
        play(1, TRACK_A, "2026-07-13T12:03:00.000Z"),
        play(2, TRACK_A, "2026-07-12T12:03:00.000Z"),
    ];
    assert_eq!(merge(&conn, "a", listens.clone()), [TRACK_A]);
    let first = page(&conn, None, 0, 100);
    assert!(merge(&conn, "a", listens.clone()).is_empty());
    // Part of it again, with a new one.
    let mut more = listens[1..].to_vec();
    more.push(play(3, TRACK_B, "2026-07-13T13:00:00.000Z"));
    assert_eq!(merge(&conn, "a", more), [TRACK_B]);

    assert_eq!(count(&conn, "listen_events"), 3);
    assert_eq!(
        counters(&conn, TRACK_A),
        (2, Some("2026-07-13T12:03:00.000Z".into()))
    );
    let after = page(&conn, None, 0, 100);
    assert_eq!(after.listens[..2], first.listens);
}

#[test]
fn listens_are_credited_to_the_device_that_sent_them() {
    let conn = host();
    merge(&conn, "a", vec![play(1, TRACK_A, "2026-07-13T12:03:00Z")]);
    merge(&conn, "b", vec![play(2, TRACK_A, "2026-07-13T12:04:00Z")]);
    let mut renamed = phone("a");
    renamed.name = "New name".into();
    renamed.kind = "tablet".into();
    let listens = upload(vec![play(3, TRACK_A, "2026-07-13T12:05:00Z")]);
    merge_listens(&conn, &renamed, &listens, NOW).unwrap();

    let page = page(&conn, None, 0, 100);
    let device_of = |i: usize| page.listens[i].device_id.clone().unwrap();
    assert_eq!(device_of(0), device_of(2));
    assert_ne!(device_of(0), device_of(1));
    let named: Vec<_> = page
        .devices
        .iter()
        .map(|d| (d.id.clone(), d.kind.as_str(), d.name.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            (device_of(0), "tablet", "New name"),
            (device_of(1), "phone", "b")
        ]
    );
    assert!(page
        .listens
        .iter()
        .all(|l| l.profile_id.as_deref() == Some("profile-1")));
}

#[test]
fn unusable_listens_are_skipped_and_the_rest_kept() {
    let conn = host();
    let good = play(1, TRACK_A, "2026-07-13T14:03:00+02:00");
    let bad = [
        NewListen {
            track_id: "gone".into(),
            ..play(2, TRACK_A, "2026-07-13T12:03:00Z")
        },
        NewListen {
            id: "not-a-uuid".into(),
            ..good.clone()
        },
        NewListen {
            id: id(1).to_uppercase(),
            ..good.clone()
        },
        NewListen {
            listened_seconds: -1.0,
            ..play(3, TRACK_A, "2026-07-13T12:03:00Z")
        },
        NewListen {
            listened_seconds: f64::NAN,
            ..play(4, TRACK_A, "2026-07-13T12:03:00Z")
        },
        play(5, TRACK_A, "yesterday"),
        NewListen {
            completion: "x".repeat(65),
            ..play(6, TRACK_A, "2026-07-13T12:03:00Z")
        },
    ];
    let mut listens = bad.to_vec();
    listens.push(good);
    assert_eq!(merge(&conn, "a", listens), [TRACK_A]);
    let page = page(&conn, None, 0, 100);
    assert_eq!(ids(&page), [id(1)]);
    assert_eq!(page.listens[0].ended_at, "2026-07-13T12:03:00.000Z");
}

#[test]
fn nothing_usable_adds_no_device() {
    let conn = host();
    assert!(merge(&conn, "a", vec![play(1, "gone", "2026-07-13T12:03:00Z")]).is_empty());
    assert_eq!(count(&conn, "listen_devices"), 0);
}

#[test]
fn a_clock_that_runs_ahead_counts_as_now() {
    let conn = host();
    let mut ahead = play(1, TRACK_A, "2031-01-01T00:03:00Z");
    ahead.started_at = "2031-01-01T00:00:00Z".into();
    merge(&conn, "a", vec![ahead]);
    let page = page(&conn, None, 0, 100);
    assert_eq!(page.listens[0].started_at, "2026-07-20T00:00:00.000Z");
    assert_eq!(page.listens[0].ended_at, "2026-07-20T00:00:00.000Z");
}

#[test]
fn another_librarys_listens_are_refused() {
    let conn = host();
    let mut other = upload(vec![play(1, TRACK_A, "2026-07-13T12:03:00Z")]);
    other.library_id = LibraryId::new("other");
    assert_eq!(
        merge_listens(&conn, &phone("a"), &other, NOW).unwrap(),
        Merged::WrongLibrary
    );
    assert_eq!(count(&conn, "listen_events"), 0);
}

#[test]
fn the_feed_reads_in_pages_and_then_only_what_is_new() {
    let conn = host();
    let at = "2026-07-13T12:03:00Z";
    merge(&conn, "a", (1..=5).map(|n| play(n, TRACK_A, at)).collect());

    let first = page(&conn, None, 0, 2);
    assert!(first.reset && first.more && first.recording);
    assert_eq!(ids(&first), [id(1), id(2)]);
    let epoch = Some(first.epoch.as_str());
    let second = page(&conn, epoch, first.seq, 2);
    assert!(!second.reset && second.more);
    assert_eq!(ids(&second), [id(3), id(4)]);
    let last = page(&conn, epoch, second.seq, 2);
    assert!(!last.more);
    assert_eq!(ids(&last), [id(5)]);

    let idle = page(&conn, epoch, last.seq, 2);
    assert!(!idle.reset && !idle.more && idle.listens.is_empty());
    assert_eq!(idle.seq, last.seq);

    // An exact page has nothing after it.
    assert!(!page(&conn, None, 0, 5).more);

    // A listen moved to another track comes again.
    conn.execute(
        "UPDATE listen_events SET track_id = ?1 WHERE id = ?2",
        params![TRACK_B, id(2)],
    )
    .unwrap();
    let moved = page(&conn, epoch, last.seq, 2);
    assert_eq!(ids(&moved), [id(2)]);
    assert_eq!(moved.listens[0].track_id, TRACK_B);
}

#[test]
fn a_cleared_or_restored_history_is_read_again_from_the_start() {
    let conn = host();
    merge(&conn, "a", vec![play(1, TRACK_A, "2026-07-13T12:03:00Z")]);
    let first = page(&conn, None, 0, 10);
    conn.execute("UPDATE library_meta SET listen_epoch = 'epoch-2'", [])
        .unwrap();
    let cleared = page(&conn, Some(&first.epoch), first.seq, 10);
    assert!(cleared.reset);
    assert_eq!(ids(&cleared), [id(1)]);

    // A backup from before the client's last page.
    let restored = page(&conn, Some("epoch-2"), 99, 10);
    assert!(restored.reset);
    assert_eq!(ids(&restored), [id(1)]);
    assert_eq!(restored.seq, 1);
}

#[test]
fn a_restored_history_that_has_caught_up_is_read_again_from_the_start() {
    let conn = host();
    let ended = "2026-07-13T12:03:00Z";
    merge(
        &conn,
        "a",
        vec![play(1, TRACK_A, ended), play(2, TRACK_A, ended)],
    );
    let first = page(&conn, None, 0, 10);
    let query = ListensQuery {
        epoch: Some(first.epoch),
        after: first.seq,
        last: first.listens.last().map(|l| l.id.clone()),
    };
    assert!(!read_listens_page(&conn, &query, true, 10).unwrap().reset);

    // Back to a backup from before the second, then two more plays.
    conn.execute_batch(&format!(
        "DELETE FROM listen_events WHERE id = '{}'; UPDATE library_meta SET listen_seq = 1;",
        id(2)
    ))
    .unwrap();
    merge(
        &conn,
        "b",
        vec![play(3, TRACK_A, ended), play(4, TRACK_A, ended)],
    );
    let restored = read_listens_page(&conn, &query, true, 10).unwrap();
    assert!(restored.reset);
    assert_eq!(ids(&restored), [id(1), id(3), id(4)]);
}

#[test]
fn a_listen_of_a_merged_track_goes_to_the_one_kept() {
    let conn = host();
    conn.execute(
        "INSERT INTO merged_tracks (old_id, track_id) VALUES ('old', ?1)",
        [TRACK_B],
    )
    .unwrap();
    let listens = vec![play(1, "old", "2026-07-13T12:03:00Z")];
    assert_eq!(merge(&conn, "a", listens), [TRACK_B]);
    assert_eq!(counters(&conn, TRACK_B).0, 1);
}
