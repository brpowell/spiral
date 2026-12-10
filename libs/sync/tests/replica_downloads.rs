//! The device's download bookkeeping in the replica: queue, removals,
//! replaced audio, the plan outbox and held reports.

use spiral_sync::replica::downloads::{
    HeldFile, HeldReportOutcome, PendingRemoval, QueuedDownload, RemovalReason,
};
use spiral_sync::replica::{Replica, ReplicaError};
use spiral_sync::{
    Change, ChangeSet, DownloadPlan, HeldReport, HeldReportResponse, HeldSet, LibraryId,
    OverrideState, PlanEdit, RecordKey, Rev, Snapshot, SwitchOffChoice, Track, TrackOverride,
};
use tempfile::TempDir;

fn track(id: &str, version: &str, size: Option<i64>) -> Track {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "title": id,
        "date_added": "2026-01-01T00:00:00Z",
        "artist_mbids": [],
        "album_artist_mbids": [],
        "file_size": size,
        "audio_version": version,
    }))
    .unwrap()
}

fn snapshot(rev: u64, tracks: Vec<Track>) -> Snapshot {
    Snapshot {
        library_id: LibraryId::new("lib"),
        rev: Rev(rev),
        tracks,
        playlists: vec![],
        playlist_tracks: vec![],
        track_lyrics: vec![],
        track_artwork: vec![],
        artist_artwork: vec![],
        playlist_artwork: vec![],
        genre_settings: vec![],
    }
}

/// A replica synced with tracks a, b, c (version 1, 100 bytes each).
fn synced() -> (TempDir, Replica) {
    let dir = tempfile::tempdir().unwrap();
    let mut r = Replica::open(dir.path().join("replica.db")).unwrap();
    r.apply_snapshot(&snapshot(
        1,
        vec![
            track("a", "1", Some(100)),
            track("b", "1", Some(100)),
            track("c", "1", Some(100)),
        ],
    ))
    .unwrap();
    (dir, r)
}

fn file(id: &str, version: &str) -> HeldFile {
    HeldFile {
        track_id: id.into(),
        audio_version: version.into(),
        byte_size: 100,
        file_name: format!("{id}-{version}.flac"),
    }
}

fn pinned(ids: &[&str], at_ms: i64) -> DownloadPlan {
    let mut plan = DownloadPlan::default();
    for id in ids {
        plan.tracks.insert(
            (*id).into(),
            TrackOverride {
                state: OverrideState::Pinned,
                at_ms,
            },
        );
    }
    plan
}

fn queue_ids(r: &Replica) -> Vec<String> {
    r.download_queue()
        .unwrap()
        .into_iter()
        .map(|q| q.track_id)
        .collect()
}

fn auto_on() -> DownloadPlan {
    DownloadPlan {
        auto: true,
        auto_at_ms: 1,
        ..DownloadPlan::default()
    }
}

#[test]
fn nothing_is_queued_or_removed_before_the_first_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let mut r = Replica::open(dir.path().join("replica.db")).unwrap();
    r.store_download_plan(&auto_on()).unwrap();
    assert!(r.download_queue().unwrap().is_empty());
    assert!(r.pending_removals().unwrap().is_empty());
}

#[test]
fn the_queue_puts_pins_first_then_catalog_order() {
    let (_dir, mut r) = synced();
    // Auto on, with c pinned at 20 and b at 10: b then c, then a.
    let mut plan = auto_on();
    plan.tracks.extend(pinned(&["c"], 20).tracks);
    plan.tracks.extend(pinned(&["b"], 10).tracks);
    r.store_download_plan(&plan).unwrap();
    assert_eq!(queue_ids(&r), ["b", "c", "a"]);
    let first = &r.download_queue().unwrap()[0];
    assert_eq!(
        first,
        &QueuedDownload {
            track_id: "b".into(),
            audio_version: "1".into(),
            file_size: Some(100),
            pinned: true,
            replaces: None,
        }
    );

    // A held track at the catalog's version isn't queued.
    r.record_download(&file("b", "1")).unwrap();
    assert_eq!(queue_ids(&r), ["c", "a"]);
}

#[test]
fn auto_off_queues_only_pins_and_exclusions_are_never_queued() {
    let (_dir, mut r) = synced();
    r.store_download_plan(&pinned(&["a"], 5)).unwrap();
    assert_eq!(queue_ids(&r), ["a"]);

    let mut plan = auto_on();
    plan.tracks.insert(
        "b".into(),
        TrackOverride {
            state: OverrideState::Excluded,
            at_ms: 5,
        },
    );
    r.store_download_plan(&plan).unwrap();
    assert_eq!(queue_ids(&r), ["a", "c"]);
}

#[test]
fn replaced_audio_keeps_the_old_file_until_the_new_one_is_recorded() {
    let (_dir, mut r) = synced();
    r.store_download_plan(&pinned(&["a"], 5)).unwrap();
    assert_eq!(r.record_download(&file("a", "1")).unwrap(), None);
    assert!(r.download_queue().unwrap().is_empty());

    // The host replaces a's audio.
    r.apply_changes(&ChangeSet {
        library_id: LibraryId::new("lib"),
        since: Rev(1),
        rev: Rev(2),
        changes: vec![Change::Upsert {
            rev: Rev(2),
            record: spiral_sync::Record::Track(track("a", "2", Some(200))),
        }],
    })
    .unwrap();

    // Queued, naming the file it replaces, which stays held and isn't removed.
    let queue = r.download_queue().unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].audio_version, "2");
    assert_eq!(queue[0].replaces, Some(file("a", "1")));
    assert!(r.pending_removals().unwrap().is_empty());
    assert_eq!(r.held_file("a").unwrap(), Some(file("a", "1")));

    // The new file must match the new size.
    let mut new = file("a", "2");
    assert!(matches!(
        r.record_download(&new),
        Err(ReplicaError::SizeMismatch {
            expected: 200,
            actual: 100,
            ..
        })
    ));
    assert_eq!(r.held_file("a").unwrap(), Some(file("a", "1")));

    // Recorded: swapped, and the old file is the one to delete.
    new.byte_size = 200;
    assert_eq!(
        r.record_download(&new).unwrap().as_deref(),
        Some("a-1.flac")
    );
    assert_eq!(r.held_file("a").unwrap(), Some(new));
    assert!(r.download_queue().unwrap().is_empty());
}

#[test]
fn a_size_is_checked_only_against_the_catalog_version_it_describes() {
    let (_dir, mut r) = synced();
    // An older version than the catalog's: its size isn't known, so it records.
    let mut old = file("a", "0");
    old.byte_size = 7;
    assert_eq!(r.record_download(&old).unwrap(), None);
    // No catalog size: anything records.
    r.apply_snapshot(&snapshot(2, vec![track("a", "1", None)]))
        .unwrap();
    let mut f = file("a", "1");
    f.byte_size = 9;
    assert_eq!(r.record_download(&f).unwrap().as_deref(), Some("a-0.flac"));
}

#[test]
fn a_tombstoned_track_is_removed_even_when_pinned() {
    let (_dir, mut r) = synced();
    r.store_download_plan(&pinned(&["a", "b"], 5)).unwrap();
    r.record_download(&file("a", "1")).unwrap();
    r.record_download(&file("b", "1")).unwrap();

    r.apply_changes(&ChangeSet {
        library_id: LibraryId::new("lib"),
        since: Rev(1),
        rev: Rev(2),
        changes: vec![Change::Delete {
            rev: Rev(2),
            key: RecordKey::Track { id: "a".into() },
        }],
    })
    .unwrap();

    assert_eq!(
        r.pending_removals().unwrap(),
        [PendingRemoval {
            file: file("a", "1"),
            reason: RemovalReason::NotInCatalog,
        }]
    );
    assert_eq!(r.record_removal("a").unwrap().as_deref(), Some("a-1.flac"));
    assert!(r.pending_removals().unwrap().is_empty());
    assert_eq!(r.record_removal("a").unwrap(), None);

    // A download that finishes after its track was deleted isn't recorded.
    assert!(matches!(
        r.record_download(&file("a", "1")),
        Err(ReplicaError::NotInCatalog { .. })
    ));
}

#[test]
fn unwanted_files_are_removed_only_once_the_host_has_sent_a_plan() {
    let (_dir, mut r) = synced();
    r.record_download(&file("a", "1")).unwrap();
    // No plan yet: it isn't an empty plan.
    assert!(r.pending_removals().unwrap().is_empty());

    r.store_download_plan(&DownloadPlan::default()).unwrap();
    assert_eq!(
        r.pending_removals().unwrap(),
        [PendingRemoval {
            file: file("a", "1"),
            reason: RemovalReason::NotWanted,
        }]
    );
}

#[test]
fn a_missing_file_queues_again() {
    let (_dir, mut r) = synced();
    r.store_download_plan(&pinned(&["a"], 5)).unwrap();
    r.record_download(&file("a", "1")).unwrap();
    assert!(r.download_queue().unwrap().is_empty());
    assert!(r.record_missing("a").unwrap());
    assert_eq!(queue_ids(&r), ["a"]);
    assert!(!r.record_missing("a").unwrap());
}

#[test]
fn outbox_edits_count_at_once_and_drop_when_the_host_answers() {
    let (_dir, mut r) = synced();
    r.store_download_plan(&pinned(&["a"], 5)).unwrap();
    r.record_download(&file("a", "1")).unwrap();

    // "Remove download" on the device: excluded at once, so a is removed.
    let remove = PlanEdit::Exclude {
        track_ids: vec!["a".into()],
        at_ms: 10,
    };
    r.edit_download_plan(&remove).unwrap();
    assert!(!r.download_plan().unwrap().wants("a"));
    assert!(r.host_download_plan().unwrap().unwrap().wants("a"));
    assert_eq!(r.pending_removals().unwrap().len(), 1);

    let pending = r.pending_plan_patch().unwrap().unwrap();
    assert_eq!(pending.patch.edits, std::slice::from_ref(&remove));

    // Another tap while the PATCH is out stays pending after the answer.
    let pin_b = PlanEdit::Pin {
        track_ids: vec!["b".into()],
        at_ms: 11,
    };
    r.edit_download_plan(&pin_b).unwrap();

    let mut answer = pinned(&["a"], 5);
    answer.apply(&remove, &HeldSet::new());
    r.plan_patch_answered_json(pending.through_seq, &serde_json::to_vec(&answer).unwrap())
        .unwrap();
    assert_eq!(r.host_download_plan().unwrap(), Some(answer));
    let next = r.pending_plan_patch().unwrap().unwrap();
    assert_eq!(next.patch.edits, [pin_b]);
    assert!(r.download_plan().unwrap().wants("b"));

    r.plan_patch_answered(next.through_seq, &DownloadPlan::default())
        .unwrap();
    assert_eq!(r.pending_plan_patch().unwrap(), None);
}

#[test]
fn switching_off_and_keeping_pins_what_is_held() {
    let (_dir, mut r) = synced();
    r.store_download_plan(&auto_on()).unwrap();
    r.record_download(&file("b", "1")).unwrap();
    r.edit_download_plan(&PlanEdit::SwitchOff {
        downloaded: SwitchOffChoice::Keep,
        at_ms: 10,
    })
    .unwrap();
    let plan = r.download_plan().unwrap();
    assert!(!plan.auto);
    assert!(plan.wants("b") && !plan.wants("a"));
    assert!(r.pending_removals().unwrap().is_empty());
    assert!(r.download_queue().unwrap().is_empty());
}

#[test]
fn held_reports_are_deltas_from_what_the_host_acknowledged() {
    let (_dir, mut r) = synced();
    r.store_download_plan(&auto_on()).unwrap();

    // Nothing held yet: an empty delta, hashing the empty set.
    let HeldReport::Delta(d) = r.next_held_report().unwrap() else {
        panic!("expected a delta");
    };
    assert!(d.added.is_empty() && d.removed.is_empty());
    assert_eq!(d.hash, HeldSet::new().hash());

    r.record_download(&file("a", "1")).unwrap();
    r.record_download(&file("b", "1")).unwrap();
    let sent = r.next_held_report().unwrap();
    let HeldReport::Delta(d) = &sent else {
        panic!("expected a delta");
    };
    assert_eq!(d.added.len(), 2);
    assert_eq!(d.hash, r.held_set().unwrap().hash());

    // A download lands while the PUT is out: the ack covers only what was sent.
    r.record_download(&file("c", "1")).unwrap();
    assert_eq!(
        r.held_report_answered(&sent, HeldReportResponse::Ok)
            .unwrap(),
        HeldReportOutcome::Acknowledged
    );
    r.record_removal("a").unwrap();
    let HeldReport::Delta(d) = r.next_held_report().unwrap() else {
        panic!("expected a delta");
    };
    let added: Vec<&str> = d.added.iter().map(|t| t.track_id.as_str()).collect();
    assert_eq!(added, ["c"]);
    assert_eq!(d.removed, ["a"]);

    // A replaced file is reported as an addition at its new version.
    let sent = r.next_held_report().unwrap();
    r.held_report_answered(&sent, HeldReportResponse::Ok)
        .unwrap();
    r.apply_snapshot(&snapshot(
        2,
        vec![track("b", "2", Some(100)), track("c", "1", Some(100))],
    ))
    .unwrap();
    r.record_download(&file("b", "2")).unwrap();
    let HeldReport::Delta(d) = r.next_held_report().unwrap() else {
        panic!("expected a delta");
    };
    assert_eq!(d.added, [file_track("b", "2")]);
    assert!(d.removed.is_empty());
}

fn file_track(id: &str, version: &str) -> spiral_sync::HeldTrack {
    spiral_sync::HeldTrack {
        track_id: id.into(),
        audio_version: version.into(),
    }
}

#[test]
fn a_mismatch_switches_to_a_full_inventory_until_acknowledged() {
    let (_dir, mut r) = synced();
    r.record_download(&file("a", "1")).unwrap();
    let sent = r.next_held_report().unwrap();
    assert!(matches!(sent, HeldReport::Delta(_)));
    // The host lost its copy (a restore): its set hashes differently.
    assert_eq!(
        r.held_report_answered_json(
            &serde_json::to_vec(&sent).unwrap(),
            br#"{"status":"inventory_needed"}"#
        )
        .unwrap(),
        HeldReportOutcome::InventoryNeeded
    );

    // Stays an inventory until the host takes one, even across a restart.
    let inventory = r.next_held_report().unwrap();
    let HeldReport::Inventory(inv) = &inventory else {
        panic!("expected an inventory");
    };
    assert_eq!(inv.held, [file_track("a", "1")]);
    assert!(matches!(
        r.held_report_answered(&inventory, HeldReportResponse::InventoryNeeded),
        Err(ReplicaError::InventoryRefused)
    ));
    assert!(matches!(
        r.next_held_report().unwrap(),
        HeldReport::Inventory(_)
    ));

    r.held_report_answered(&inventory, HeldReportResponse::Ok)
        .unwrap();
    let HeldReport::Delta(d) = r.next_held_report().unwrap() else {
        panic!("expected a delta");
    };
    assert!(d.added.is_empty() && d.removed.is_empty());
}

#[test]
fn bookkeeping_survives_reopening_and_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replica.db");
    {
        let mut r = Replica::open(&path).unwrap();
        r.apply_snapshot(&snapshot(1, vec![track("a", "1", Some(100))]))
            .unwrap();
        r.store_download_plan(&pinned(&["a"], 5)).unwrap();
        r.record_download(&file("a", "1")).unwrap();
        r.edit_download_plan(&PlanEdit::Pin {
            track_ids: vec!["b".into()],
            at_ms: 6,
        })
        .unwrap();
    }
    let mut r = Replica::open(&path).unwrap();
    // A snapshot replaces the catalog only.
    r.apply_snapshot(&snapshot(9, vec![track("a", "1", Some(100))]))
        .unwrap();
    assert_eq!(r.held_files().unwrap(), [file("a", "1")]);
    assert!(r.pending_plan_patch().unwrap().is_some());
    assert!(r.host_download_plan().unwrap().is_some());
}

#[test]
fn statuses_cover_the_catalog_with_pending_edits() {
    use spiral_sync::DownloadStatus::*;
    let (_dir, mut r) = synced();
    assert!(r.download_statuses().unwrap().is_empty());
    r.store_download_plan(&pinned(&["a", "b"], 1)).unwrap();
    r.record_download(&file("a", "1")).unwrap();
    r.record_download(&file("c", "1")).unwrap();
    let statuses = r.download_statuses().unwrap();
    assert_eq!(statuses.get("a"), Some(&Downloaded));
    assert_eq!(statuses.get("b"), Some(&Queued));
    assert_eq!(statuses.get("c"), Some(&Removing));

    // A tap not yet sent counts at once.
    r.edit_download_plan(&PlanEdit::Exclude {
        track_ids: vec!["a".into()],
        at_ms: 5,
    })
    .unwrap();
    let statuses = r.download_statuses().unwrap();
    assert_eq!(statuses.get("a"), Some(&Removing));

    // New audio for c, pinned again: held at the old version is out of date.
    r.edit_download_plan(&PlanEdit::Pin {
        track_ids: vec!["c".into()],
        at_ms: 6,
    })
    .unwrap();
    r.apply_snapshot(&snapshot(
        2,
        vec![
            track("a", "1", Some(100)),
            track("b", "1", Some(100)),
            track("c", "2", Some(100)),
        ],
    ))
    .unwrap();
    let statuses = r.download_statuses().unwrap();
    assert_eq!(statuses.get("c"), Some(&OutOfDate));
    assert_eq!(statuses.len(), 3);
}

#[test]
fn switch_on_preview_counts_what_is_missing_removed_tracks_too() {
    let (_dir, mut r) = synced();
    r.store_download_plan(&DownloadPlan::default()).unwrap();
    r.record_download(&file("a", "1")).unwrap();
    r.edit_download_plan(&PlanEdit::Exclude {
        track_ids: vec!["c".into()],
        at_ms: 1,
    })
    .unwrap();
    let preview = r.switch_on_preview().unwrap();
    assert_eq!((preview.tracks, preview.bytes), (2, 200));
    assert_eq!(r.held_summary().unwrap(), (1, 100));
}

#[test]
fn switching_on_for_new_tracks_waits_for_the_library_to_grow() {
    let (_dir, mut r) = synced();
    r.store_download_plan(&DownloadPlan::default()).unwrap();
    r.edit_download_plan(&PlanEdit::Pin {
        track_ids: vec!["a".into()],
        at_ms: 1,
    })
    .unwrap();
    r.switch_on_for_new_tracks(2).unwrap();
    let queued = |r: &Replica| -> Vec<String> {
        r.download_queue()
            .unwrap()
            .into_iter()
            .map(|d| d.track_id)
            .collect()
    };
    assert!(r.download_plan().unwrap().auto);
    assert_eq!(queued(&r), ["a"]);

    r.apply_snapshot(&snapshot(
        2,
        vec![
            track("a", "1", Some(100)),
            track("b", "1", Some(100)),
            track("c", "1", Some(100)),
            track("new", "1", Some(100)),
        ],
    ))
    .unwrap();
    assert_eq!(queued(&r), ["a", "new"]);
    // Both edits go to the host.
    let patch = r.pending_plan_patch().unwrap().unwrap().patch;
    assert_eq!(patch.edits.len(), 3);
}
