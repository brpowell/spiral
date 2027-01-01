use super::*;
use crate::db::get_track_by_id;
use crate::source_test_support::{add_user_source, conn, insert_track, TempDir};

fn library() -> Connection {
    let conn = conn();
    assert_eq!(add_user_source(&conn, Path::new("/music")), 1);
    conn
}

fn event_count(conn: &Connection, track_id: &TrackId) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM listen_events WHERE track_id = ?1",
        params![track_id],
        |row| row.get(0),
    )
    .unwrap()
}

fn computer(install: &str, name: &str) -> ThisComputer {
    ThisComputer {
        install_id: install.into(),
        name: name.into(),
    }
}

/// `(kind, name, install_id)` of every device, oldest first.
fn devices(conn: &Connection) -> Vec<(String, String, Option<String>)> {
    conn.prepare("SELECT kind, name, install_id FROM listen_devices ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn seqs(conn: &Connection) -> Vec<(String, i64)> {
    conn.prepare("SELECT track_id, seq FROM listen_events ORDER BY seq")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn text(conn: &Connection, sql: &str) -> String {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn sample_listen(track_id: &TrackId, completion: &str) -> ListenEventInput {
    ListenEventInput {
        track_id: track_id.clone(),
        started_at: "2026-07-13T12:00:00Z".into(),
        ended_at: "2026-07-13T12:01:00Z".into(),
        listened_seconds: 60.0,
        library_listened_seconds: 60.0,
        skin_listened_seconds: 0.0,
        track_duration_seconds: Some(180.0),
        completion: completion.into(),
        source: "library".into(),
        ui_mode: "library".into(),
        theme_id: None,
        theme_name: None,
        skin_id: None,
        skin_name: None,
        visualizer_id: None,
        visualizer_name: None,
    }
}

#[test]
fn record_listen_event_inserts_and_updates_counters() {
    let mut conn = library();
    let id = insert_track(&conn, "a.mp3", 1);

    let mut event = sample_listen(&id, "natural_end");
    event.ended_at = "2026-07-13T12:03:00.000Z".into();
    event.listened_seconds = 180.0;
    event.library_listened_seconds = 40.0;
    event.skin_listened_seconds = 140.0;
    event.ui_mode = "skin".into();
    event.theme_id = Some("obsidian".into());
    event.theme_name = Some("Obsidian".into());
    event.skin_id = Some("vanilla".into());
    event.skin_name = Some("Spiral Default".into());
    event.visualizer_id = Some("bars".into());
    event.visualizer_name = Some("Bars".into());

    let result = record(&mut conn, &event, None).unwrap();

    assert_eq!(
        uuid::Uuid::parse_str(result.event_id.as_str())
            .unwrap()
            .get_version_num(),
        7
    );
    assert_eq!(result.play_count, 1);
    assert!(result.counted);
    assert!(result.recorded);
    assert_eq!(result.last_played_at, "2026-07-13T12:03:00.000Z");

    let track = get_track_by_id(&conn, &id).unwrap().unwrap();
    assert_eq!(track.play_count, 1);
    assert_eq!(
        track.last_played_at.as_deref(),
        Some("2026-07-13T12:03:00.000Z")
    );

    assert_eq!(event_count(&conn, &id), 1);

    let (completion, theme_id, theme_name, skin_name, ui_mode, lib_s, skin_s): (
        String,
        String,
        String,
        String,
        String,
        f64,
        f64,
    ) = conn
        .query_row(
            "SELECT completion, theme_id, theme_name, skin_name, ui_mode,
                    library_listened_seconds, skin_listened_seconds
             FROM listen_events WHERE id = ?1",
            params![result.event_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(completion, "natural_end");
    assert_eq!(theme_id, "obsidian");
    assert_eq!(theme_name, "Obsidian");
    assert_eq!(skin_name, "Spiral Default");
    assert_eq!(ui_mode, "skin");
    assert_eq!(lib_s, 40.0);
    assert_eq!(skin_s, 140.0);
}

#[test]
fn record_listen_event_short_skip_does_not_count() {
    let mut conn = library();
    let id = insert_track(&conn, "a.mp3", 1);

    let mut event = sample_listen(&id, "skipped");
    event.ended_at = "2026-07-13T12:00:10Z".into();
    event.listened_seconds = 10.0;
    event.track_duration_seconds = Some(180.0);

    let result = record(&mut conn, &event, None).unwrap();

    assert!(result.recorded);
    assert!(!result.counted);
    assert_eq!(result.play_count, 0);
    assert_eq!(result.last_played_at, "");
    assert_eq!(event_count(&conn, &id), 1);

    let last_played_at: Option<String> = conn
        .query_row(
            "SELECT last_played_at FROM tracks WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(last_played_at.is_none());
}

#[test]
fn skip_listen_event_recording_leaves_history_untouched() {
    let mut conn = library();
    let id = insert_track(&conn, "a.mp3", 1);
    record(&mut conn, &sample_listen(&id, "natural_end"), None).unwrap();

    let result = skip_recording(&conn, &id).unwrap();
    assert!(!result.recorded);
    assert!(!result.counted);
    assert_eq!(result.event_id, EventId::default());
    assert_eq!(result.play_count, 1);
    assert_eq!(event_count(&conn, &id), 1);
}

#[test]
fn clear_listen_events_all_resets_counters() {
    let mut conn = library();
    let a = insert_track(&conn, "a.mp3", 1);
    let b = insert_track(&conn, "b.mp3", 1);
    record(&mut conn, &sample_listen(&a, "natural_end"), None).unwrap();
    record(&mut conn, &sample_listen(&b, "natural_end"), None).unwrap();

    let cleared = clear(&conn, None).unwrap();
    assert_eq!(cleared.deleted_events, 2);
    assert!(cleared.reset_counters);
    assert_eq!(event_count(&conn, &a), 0);
    assert_eq!(get_track_by_id(&conn, &a).unwrap().unwrap().play_count, 0);
    let last_played_at: Option<String> = conn
        .query_row(
            "SELECT last_played_at FROM tracks WHERE id = ?1",
            params![a],
            |row| row.get(0),
        )
        .unwrap();
    assert!(last_played_at.is_none());
}

#[test]
fn clear_listen_events_within_hours_keeps_older_rows() {
    let mut conn = library();
    let id = insert_track(&conn, "a.mp3", 1);

    let mut old = sample_listen(&id, "natural_end");
    old.ended_at = "2020-01-01T00:00:00.000Z".into();
    record(&mut conn, &old, None).unwrap();

    let mut recent = sample_listen(&id, "natural_end");
    recent.ended_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    record(&mut conn, &recent, None).unwrap();

    assert_eq!(event_count(&conn, &id), 2);
    let cleared = clear(&conn, Some(24)).unwrap();
    assert_eq!(cleared.deleted_events, 1);
    assert!(cleared.reset_counters);
    assert_eq!(event_count(&conn, &id), 1);
    assert_eq!(get_track_by_id(&conn, &id).unwrap().unwrap().play_count, 1);

    let ended_at: String = conn
        .query_row(
            "SELECT ended_at FROM listen_events WHERE track_id = ?1",
            params![id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(ended_at, "2020-01-01T00:00:00.000Z");
}

#[test]
fn a_late_listen_counts_but_does_not_move_last_played_back() {
    let mut conn = library();
    let id = insert_track(&conn, "a.mp3", 1);
    record(&mut conn, &sample_listen(&id, "natural_end"), None).unwrap();
    let mut late = sample_listen(&id, "natural_end");
    late.ended_at = "2026-07-01T12:01:00.000Z".into();
    let result = record(&mut conn, &late, None).unwrap();
    assert_eq!(result.play_count, 2);
    assert_eq!(result.last_played_at, "2026-07-13T12:01:00.000Z");
}

#[test]
fn listens_name_the_computer_and_profile_they_came_from() {
    let mut conn = library();
    let id = insert_track(&conn, "a.mp3", 1);
    let studio = computer("install-1", "Studio Mac");
    for _ in 0..2 {
        record(&mut conn, &sample_listen(&id, "skipped"), Some(&studio)).unwrap();
    }
    // The same library opened on another computer, then back on a renamed first one.
    let laptop = computer("install-2", "Laptop");
    record(&mut conn, &sample_listen(&id, "skipped"), Some(&laptop)).unwrap();
    let renamed = computer("install-1", "Studio");
    record(&mut conn, &sample_listen(&id, "skipped"), Some(&renamed)).unwrap();

    assert_eq!(
        devices(&conn),
        [
            ("computer".into(), "Studio".into(), Some("install-1".into())),
            ("computer".into(), "Laptop".into(), Some("install-2".into())),
        ]
    );
    let per_device: Vec<(String, i64)> = conn
        .prepare(
            "SELECT d.name, COUNT(*) FROM listen_events e
             JOIN listen_devices d ON d.id = e.device_id GROUP BY d.id ORDER BY d.id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(per_device, [("Studio".into(), 3), ("Laptop".into(), 1)]);
    let other_profiles: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM listen_events
             WHERE profile_id IS NOT (SELECT default_profile_id FROM library_meta)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(other_profiles, 0);
}

#[test]
fn the_first_computer_takes_over_the_upgrades_device() {
    let mut conn = library();
    let id = insert_track(&conn, "a.mp3", 1);
    conn.execute(
        "INSERT INTO listen_devices (id, kind, name) VALUES ('old', 'computer', 'Computer')",
        [],
    )
    .unwrap();
    let studio = computer("install-1", "Studio Mac");
    record(&mut conn, &sample_listen(&id, "skipped"), Some(&studio)).unwrap();
    record(
        &mut conn,
        &sample_listen(&id, "skipped"),
        Some(&computer("install-2", "Laptop")),
    )
    .unwrap();
    assert_eq!(devices(&conn).len(), 2);
    assert_eq!(
        text(&conn, "SELECT name FROM listen_devices WHERE id = 'old'"),
        "Studio Mac"
    );
}

#[test]
fn a_computers_id_is_made_once_and_replaced_only_when_damaged() {
    let tmp = TempDir::new("listen-device");
    let dir = tmp.0.join("app");
    let first = ThisComputer::load(&dir, "A".into()).unwrap();
    let again = ThisComputer::load(&dir, "A".into()).unwrap();
    assert_eq!(first.install_id, again.install_id);
    fs::write(dir.join(MACHINE_ID_FILE), "nonsense").unwrap();
    let replaced = ThisComputer::load(&dir, "A".into()).unwrap();
    assert!(uuid::Uuid::parse_str(&replaced.install_id).is_ok());
    assert_ne!(first.install_id, replaced.install_id);
}

#[test]
fn every_listen_gets_the_next_place_in_the_feed_and_a_moved_one_a_new_place() {
    let conn = library();
    let a = insert_track(&conn, "a.mp3", 1);
    let b = insert_track(&conn, "b.mp3", 1);
    add_test_plays(&conn, &a, 2);
    add_test_plays(&conn, &b, 1);
    let (a_id, b_id) = (a.to_string(), b.to_string());
    assert_eq!(
        seqs(&conn),
        [(a_id.clone(), 1), (a_id, 2), (b_id.clone(), 3)]
    );

    let rev = text(&conn, "SELECT CAST(rev AS TEXT) FROM library_meta");
    conn.execute("UPDATE listen_events SET track_id = ?1 WHERE seq = 1", [&b])
        .unwrap();
    // Setting the same track again is no change.
    conn.execute("UPDATE listen_events SET track_id = track_id", [])
        .unwrap();
    assert_eq!(
        seqs(&conn),
        [(a.to_string(), 2), (b_id.clone(), 3), (b_id, 4)]
    );
    // Plays are not catalog changes.
    assert_eq!(
        text(&conn, "SELECT CAST(rev AS TEXT) FROM library_meta"),
        rev
    );
}

#[test]
fn clearing_recent_history_lowers_play_counts_and_starts_a_new_epoch() {
    let mut conn = library();
    let id = insert_track(&conn, "a.mp3", 1);
    add_test_plays(&conn, &id, 2);
    let mut recent = sample_listen(&id, "natural_end");
    recent.ended_at = format_time_ms(Utc::now().timestamp_millis()).unwrap();
    assert_eq!(record(&mut conn, &recent, None).unwrap().play_count, 3);
    let epoch = text(&conn, "SELECT listen_epoch FROM library_meta");

    let cleared = clear(&conn, Some(1)).unwrap();
    assert_eq!(cleared.deleted_events, 1);
    assert!(cleared.reset_counters);
    assert_eq!(
        counters(&conn, &id).unwrap(),
        (2, "2026-07-13T12:04:00.000Z".into())
    );
    assert_ne!(text(&conn, "SELECT listen_epoch FROM library_meta"), epoch);
    // Places are never handed out twice, so a device behind the clear can't mistake one.
    add_test_plays(&conn, &id, 1);
    assert_eq!(seqs(&conn).last().unwrap().1, 4);
}
