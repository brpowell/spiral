//! Download bookkeeping through the bindings' API, as the app's download
//! engine drives it.

use serde_json::{json, Value};
use spiral_core::{
    DownloadPlanEdit, HeldFile, HeldReportOutcome, RemovalReason, Replica, SpiralError,
};
use std::sync::Arc;
use tempfile::TempDir;

const SNAPSHOT: &str = include_str!("fixtures/snapshot.json");

fn synced() -> (TempDir, Arc<Replica>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replica.db");
    let replica = Replica::open(path.to_str().unwrap().to_owned()).unwrap();
    replica
        .apply_snapshot_json(SNAPSHOT.as_bytes().to_vec())
        .unwrap();
    (dir, replica)
}

fn file(id: &str, size: u64) -> HeldFile {
    HeldFile {
        track_id: id.into(),
        audio_version: "1".into(),
        byte_size: size,
        file_name: format!("{id}.flac"),
    }
}

fn parse(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

#[test]
fn a_tap_downloads_reports_and_removes() {
    let (_dir, r) = synced();
    r.store_download_plan_json(br#"{"auto":false}"#.to_vec())
        .unwrap();
    assert!(r.download_queue().unwrap().is_empty());

    // Download t2: queued at once, before the host has heard.
    r.edit_download_plan(DownloadPlanEdit::Pin {
        track_ids: vec!["t2".into()],
    })
    .unwrap();
    let plan = r.download_plan().unwrap();
    assert_eq!(plan.pinned, ["t2"]);
    assert!(plan.from_host && !plan.auto);
    let queue = r.download_queue().unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].track_id, "t2");
    assert_eq!(queue[0].file_size, Some(1000));
    assert!(queue[0].pinned);

    // The PATCH body carries the edit; the host answers with its plan.
    let patch = r.pending_plan_patch().unwrap().unwrap();
    let body = parse(&patch.body);
    assert_eq!(body["edits"][0]["op"], "pin");
    assert_eq!(body["edits"][0]["track_ids"], json!(["t2"]));
    let at_ms = body["edits"][0]["at_ms"].clone();
    let host_plan = json!({"auto": false, "tracks": {"t2": {"state": "pinned", "at_ms": at_ms}}});
    r.plan_patch_answered_json(patch.through_seq, serde_json::to_vec(&host_plan).unwrap())
        .unwrap();
    assert_eq!(r.pending_plan_patch().unwrap(), None);

    // A short file is refused; the right one is recorded.
    assert!(matches!(
        r.record_download(file("t2", 999)),
        Err(SpiralError::SizeMismatch {
            expected: 1000,
            actual: 999,
            ..
        })
    ));
    assert_eq!(r.record_download(file("t2", 1000)).unwrap(), None);
    assert_eq!(r.held_file("t2".into()).unwrap(), Some(file("t2", 1000)));

    // The PUT body is a delta; the host acknowledges it.
    let report = r.next_held_report().unwrap();
    assert!(!report.is_inventory);
    let body = parse(&report.body);
    assert_eq!(body["type"], "delta");
    assert_eq!(
        body["added"],
        json!([{"track_id": "t2", "audio_version": "1"}])
    );
    assert_eq!(
        r.held_report_answered_json(report.body, br#"{"status":"ok"}"#.to_vec())
            .unwrap(),
        HeldReportOutcome::Acknowledged
    );

    // "Remove download": excluded, so the file goes.
    r.edit_download_plan(DownloadPlanEdit::Exclude {
        track_ids: vec!["t2".into()],
    })
    .unwrap();
    assert_eq!(r.download_plan().unwrap().excluded, ["t2"]);
    let removals = r.pending_removals().unwrap();
    assert_eq!(removals.len(), 1);
    assert_eq!(removals[0].reason, RemovalReason::NotWanted);
    assert_eq!(
        r.record_removal("t2".into()).unwrap().as_deref(),
        Some("t2.flac")
    );
    assert!(r.held_files().unwrap().is_empty());
}

#[test]
fn an_inventory_follows_a_mismatch() {
    let (_dir, r) = synced();
    r.record_download(file("t1", 1000)).unwrap();
    let delta = r.next_held_report().unwrap();
    assert_eq!(
        r.held_report_answered_json(delta.body, br#"{"status":"inventory_needed"}"#.to_vec())
            .unwrap(),
        HeldReportOutcome::InventoryNeeded
    );
    let inventory = r.next_held_report().unwrap();
    assert!(inventory.is_inventory);
    assert_eq!(
        parse(&inventory.body)["held"],
        json!([{"track_id": "t1", "audio_version": "1"}])
    );
    assert!(matches!(
        r.held_report_answered_json(
            inventory.body.clone(),
            br#"{"status":"inventory_needed"}"#.to_vec()
        ),
        Err(SpiralError::InventoryRefused)
    ));
    r.held_report_answered_json(inventory.body, br#"{"status":"ok"}"#.to_vec())
        .unwrap();
    assert!(!r.next_held_report().unwrap().is_inventory);
}

#[test]
fn switching_on_and_off_from_the_device() {
    let (_dir, r) = synced();
    r.edit_download_plan(DownloadPlanEdit::SwitchOn {
        clear_exclusions: false,
    })
    .unwrap();
    let plan = r.download_plan().unwrap();
    assert!(plan.auto && !plan.from_host);
    assert_eq!(r.download_queue().unwrap().len(), 5);

    r.record_download(file("t1", 1000)).unwrap();
    r.edit_download_plan(DownloadPlanEdit::SwitchOff {
        keep_downloaded: true,
    })
    .unwrap();
    let plan = r.download_plan().unwrap();
    assert!(!plan.auto);
    assert_eq!(plan.pinned, ["t1"]);
    assert_eq!(
        parse(&r.pending_plan_patch().unwrap().unwrap().body)["edits"][1]["downloaded"],
        "keep"
    );
}

#[test]
fn statuses_groups_and_the_switch_on_preview() {
    use spiral_core::{group_download_status, DownloadStatus, GroupCoverage};
    let (_dir, r) = synced();
    r.store_download_plan_json(br#"{"auto":false}"#.to_vec())
        .unwrap();
    assert!(r.download_statuses().unwrap().is_empty());
    assert!(r.tracks().unwrap().iter().all(|t| t.audio_version == "1"));

    // Download the album Homogenic: its tracks queue at once.
    let homogenic = r
        .albums()
        .unwrap()
        .into_iter()
        .find(|a| a.title.as_deref() == Some("Homogenic"))
        .unwrap();
    let ids = r.album_track_ids(homogenic.key.clone()).unwrap();
    assert_eq!(ids, homogenic.track_ids);
    assert!(r.album_track_ids("nope".into()).unwrap().is_empty());
    r.edit_download_plan(DownloadPlanEdit::Pin {
        track_ids: ids.clone(),
    })
    .unwrap();
    r.record_download(file("t2", 1000)).unwrap();
    let statuses = r.download_statuses().unwrap();
    assert_eq!(statuses.len(), 3);
    assert_eq!(statuses["t2"], DownloadStatus::Downloaded);
    assert_eq!(statuses["t1"], DownloadStatus::Queued);
    let of = |ids: &[String]| {
        group_download_status(
            ids.iter()
                .map(|id| {
                    statuses
                        .get(id)
                        .copied()
                        .unwrap_or(DownloadStatus::NotDownloaded)
                })
                .collect(),
        )
    };
    let album = of(&ids);
    assert_eq!(
        (album.tracks, album.downloaded, album.wanted, album.held),
        (3, 1, 3, 1)
    );
    assert_eq!(album.coverage, GroupCoverage::Some);

    // The playlist, in its own order: t4 then t1.
    let mix = r.playlist_track_ids("p1".into()).unwrap();
    assert_eq!(mix, ["t4", "t1"]);
    assert!(r.playlist_track_ids("nope".into()).unwrap().is_empty());
    let playlist = of(&mix);
    assert_eq!(playlist.coverage, GroupCoverage::None);
    assert_eq!(playlist.wanted, 1);

    // Remove download on the album, then the switch-on preview names it.
    r.edit_download_plan(DownloadPlanEdit::Exclude {
        track_ids: ids.clone(),
    })
    .unwrap();
    assert_eq!(
        r.download_statuses().unwrap()["t2"],
        DownloadStatus::Removing
    );
    let preview = r.switch_on_preview().unwrap();
    assert_eq!(preview.tracks, 2);
    assert_eq!(preview.bytes, 2000);
    assert_eq!(preview.bytes_to_download, 2000);
    let mut excluded = preview.excluded.clone();
    let mut expected = ids.clone();
    excluded.sort();
    expected.sort();
    assert_eq!(excluded, expected);
    assert_eq!(preview.excluded_bytes, 3000);
    assert_eq!(preview.excluded_bytes_to_download, 2000);
}
