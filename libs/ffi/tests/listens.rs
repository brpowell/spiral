//! The listening history through the bindings' API, as the app drives it.

use serde_json::{json, Value};
use spiral_core::{ListenEnd, ListensOutcome, ListensPlace, LocalListen, Replica};
use std::sync::Arc;
use tempfile::TempDir;

const SNAPSHOT: &str = include_str!("fixtures/snapshot.json");
/// 2026-07-20T00:00:00Z.
const NOW: i64 = 1_784_505_600_000;

fn open(dir: &TempDir, file: &str) -> Arc<Replica> {
    let path = |file: &str| dir.path().join(file).to_str().unwrap().to_owned();
    Replica::open_with_unsent(path(file), path("unsent.db")).unwrap()
}

fn synced(dir: &TempDir, file: &str) -> Arc<Replica> {
    let replica = open(dir, file);
    replica
        .apply_snapshot_json(SNAPSHOT.as_bytes().to_vec())
        .unwrap();
    replica
}

fn listen(track: &str, seconds: f64) -> LocalListen {
    LocalListen {
        track_id: track.into(),
        started_at_ms: NOW - 200_000,
        ended_at_ms: NOW,
        listened_seconds: seconds,
        track_duration_seconds: Some(200.0),
    }
}

fn page(listens: Value, seq: u64, more: bool) -> Vec<u8> {
    let page = json!({
        "library_id": "lib-1", "epoch": "e1", "reset": false, "seq": seq, "more": more,
        "recording": true, "listens": listens,
        "devices": [{ "id": "d1", "kind": "computer", "name": "Mac" }],
    });
    serde_json::to_vec(&page).unwrap()
}

#[test]
fn a_play_is_recorded_sent_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let r = synced(&dir, "1.db");
    assert!(!r.recover_open_listen().unwrap());
    assert_eq!(r.pending_listens().unwrap(), None);

    r.checkpoint_listen(listen("t1", 30.0)).unwrap();
    assert!(r
        .record_listen(listen("t1", 200.0), ListenEnd::Finished)
        .unwrap());
    r.record_listen(listen("t2", 5.0), ListenEnd::Skipped)
        .unwrap();
    r.record_listen(listen("t2", 40.0), ListenEnd::Interrupted)
        .unwrap();

    let pending = r.pending_listens().unwrap().unwrap();
    assert!(!pending.more);
    let body: Value = serde_json::from_slice(&pending.body).unwrap();
    assert_eq!(body["library_id"], "lib-1");
    let completions: Vec<&str> = body["listens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["completion"].as_str().unwrap())
        .collect();
    assert_eq!(completions, ["natural_end", "skipped", "interrupted"]);
    r.listens_uploaded_json(pending.body, br#"{"recording":true}"#.to_vec())
        .unwrap();
    assert_eq!(r.pending_listens().unwrap(), None);

    let nowhere = ListensPlace {
        epoch: None,
        after: 0,
        last: None,
    };
    assert_eq!(r.listens_place().unwrap(), nowhere);
    let mut theirs = body["listens"][0].clone();
    theirs["id"] = json!("0");
    theirs["device_id"] = json!("d1");
    let outcome = r
        .apply_listens_page_json(page(json!([theirs]), 1, true))
        .unwrap();
    let applied = |changed, more| ListensOutcome::Applied { changed, more };
    assert_eq!(outcome, applied(true, true));
    let outcome = r
        .apply_listens_page_json(page(body["listens"].clone(), 5, false))
        .unwrap();
    assert_eq!(outcome, applied(true, false));
    let outcome = r.apply_listens_page_json(page(json!([]), 5, false));
    assert_eq!(outcome.unwrap(), applied(false, false));
    let place = ListensPlace {
        epoch: Some("e1".into()),
        after: 5,
        last: body["listens"]
            .as_array()
            .unwrap()
            .last()
            .map(|l| l["id"].as_str().unwrap().to_string()),
    };
    assert_eq!(r.listens_place().unwrap(), place);

    let stats = r.play_stats().unwrap();
    assert_eq!(stats["t1"].play_count, 2);
    assert_eq!(stats["t1"].last_played_at_ms, NOW);
    assert_eq!(stats["t2"].play_count, 1);
    // Two full plays on one day, the second worth half.
    let scores = r.track_scores(NOW).unwrap();
    assert!((scores["t1"] - 1.5).abs() < 1e-9);
}

#[test]
fn unsent_plays_outlive_the_replica() {
    let dir = tempfile::tempdir().unwrap();
    let first = synced(&dir, "1.db");
    first
        .record_listen(listen("t1", 200.0), ListenEnd::Finished)
        .unwrap();
    first.checkpoint_listen(listen("t2", 40.0)).unwrap();
    drop(first);
    std::fs::remove_file(dir.path().join("1.db")).unwrap();

    let second = open(&dir, "2.db");
    assert!(second.recover_open_listen().unwrap());
    assert!(second.play_stats().unwrap().is_empty());
    second
        .apply_snapshot_json(SNAPSHOT.as_bytes().to_vec())
        .unwrap();
    let stats = second.play_stats().unwrap();
    assert_eq!((stats["t1"].play_count, stats["t2"].play_count), (1, 1));
}
