use super::*;
use crate::source_test_support::{add_user_source, conn};
use rusqlite::params;
use std::path::Path;

fn track(id: &str, version: &str, size: u64) -> CatalogTrack {
    CatalogTrack {
        id: id.into(),
        title: format!("Song {id}"),
        artist: Some("Artist".into()),
        album: Some("Album".into()),
        file_size: Some(size),
        audio_version: version.into(),
    }
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn plan(edits: &[PlanEdit], held: &HeldSet) -> DownloadPlan {
    let mut plan = DownloadPlan::default();
    // Each edit a millisecond after the last, as a host stamps them.
    let edits: Vec<PlanEdit> = edits
        .iter()
        .enumerate()
        .map(|(i, edit)| {
            let mut edit = edit.clone();
            match &mut edit {
                PlanEdit::Pin { at_ms, .. }
                | PlanEdit::Exclude { at_ms, .. }
                | PlanEdit::SwitchOn { at_ms, .. }
                | PlanEdit::SwitchOff { at_ms, .. } => *at_ms = i as i64 + 1,
            }
            edit
        })
        .collect();
    plan.apply_all(&edits, held);
    plan
}

fn all() -> DownloadsQuery {
    DownloadsQuery {
        status: None,
        ranges: vec![PageRange {
            offset: 0,
            limit: MAX_PAGE,
        }],
    }
}

fn statuses(page: &DeviceDownloads) -> Vec<(&str, TrackDownloadStatus)> {
    page.pages[0]
        .tracks
        .iter()
        .map(|t| (t.id.as_str(), t.status))
        .collect()
}

/// Each status, from a plan with auto off and a few pins: what the phone
/// confirmed shows as Downloaded, the rest as Queued or Removing.
#[test]
fn each_track_has_its_status() {
    let catalog = [
        track("a", "1", 10),
        track("b", "1", 20),
        track("c", "2", 30),
        track("d", "1", 40),
    ];
    let mut held = HeldSet::default();
    held.insert("a", "1"); // pinned, current
    held.insert("c", "1"); // pinned, old audio
    held.insert("d", "1"); // not wanted any more
    held.insert("gone", "1"); // deleted from the library
    let plan = plan(
        &[PlanEdit::Pin {
            track_ids: ids(&["a", "b", "c"]),
            at_ms: 0,
        }],
        &held,
    );

    let page = device_downloads(&catalog, &plan, &held, &all());
    use TrackDownloadStatus::*;
    assert_eq!(
        statuses(&page),
        [
            ("a", Downloaded),
            ("b", Queued),
            ("c", OutOfDate),
            ("d", Removing),
            ("gone", Removing),
        ]
    );
    assert_eq!(
        page.pages[0].tracks[4].title, None,
        "a deleted track has no title"
    );
    assert_eq!(
        page.counts,
        StatusCounts {
            downloaded: 1,
            queued: 1,
            removing: 2,
            out_of_date: 1,
            not_downloaded: 0,
        }
    );
    assert!(!page.auto);
    assert_eq!(page.total, 5);
}

#[test]
fn a_filter_pages_through_matching_tracks_and_counts_stay_whole() {
    let catalog: Vec<CatalogTrack> = (0..10).map(|i| track(&format!("t{i}"), "1", 1)).collect();
    let held = HeldSet::default();
    let plan = plan(
        &[PlanEdit::Pin {
            track_ids: ids(&["t1", "t3", "t5", "t7"]),
            at_ms: 0,
        }],
        &held,
    );
    let page = device_downloads(
        &catalog,
        &plan,
        &held,
        &DownloadsQuery {
            status: Some(TrackDownloadStatus::Queued),
            ranges: vec![
                PageRange {
                    offset: 1,
                    limit: 2,
                },
                PageRange {
                    offset: 3,
                    limit: 5,
                },
                PageRange {
                    offset: 9,
                    limit: 5,
                },
            ],
        },
    );
    assert_eq!(page.total, 4);
    let ids =
        |i: usize| -> Vec<&str> { page.pages[i].tracks.iter().map(|t| t.id.as_str()).collect() };
    // Several pages from one read, each where it was asked for.
    assert_eq!(page.pages[0].offset, 1);
    assert_eq!(ids(0), ["t3", "t5"]);
    assert_eq!(ids(1), ["t7"]);
    assert!(ids(2).is_empty(), "past the end");
    assert_eq!(page.counts.queued, 4);
    assert_eq!(page.counts.not_downloaded, 6);
}

#[test]
fn pages_and_ranges_are_capped() {
    let catalog: Vec<CatalogTrack> = (0..MAX_PAGE + 5)
        .map(|i| track(&format!("t{i:05}"), "1", 1))
        .collect();
    let page = device_downloads(
        &catalog,
        &DownloadPlan::default(),
        &HeldSet::default(),
        &DownloadsQuery {
            status: None,
            ranges: vec![
                PageRange {
                    offset: 0,
                    limit: usize::MAX,
                };
                MAX_RANGES + 3
            ],
        },
    );
    assert_eq!(page.pages.len(), MAX_RANGES);
    assert_eq!(page.pages[0].tracks.len(), MAX_PAGE);
    assert_eq!(page.total, MAX_PAGE + 5);
}

/// The switch-on prompt counts what is still to download, and how many
/// tracks the user removed earlier.
#[test]
fn the_switch_on_preview_leaves_out_held_and_excluded_tracks() {
    let catalog = [
        track("a", "1", 100),
        track("b", "1", 200),
        track("c", "2", 300),
        track("x", "1", 1000),
    ];
    let mut held = HeldSet::default();
    held.insert("a", "1");
    held.insert("c", "1");
    let plan = plan(
        &[PlanEdit::Exclude {
            track_ids: ids(&["x"]),
            at_ms: 0,
        }],
        &held,
    );
    let page = device_downloads(&catalog, &plan, &held, &all());
    assert_eq!(
        page.switch_on,
        SwitchOnPreview {
            excluded: 1,
            // b, and c's new audio.
            tracks: 2,
            bytes: 500,
            tracks_with_excluded: 3,
            bytes_with_excluded: 1500,
        }
    );
}

/// "Not now": what the device has or was sent stays, the rest of the library
/// waits, and only tracks added later download.
#[test]
fn switching_on_for_new_tracks_leaves_the_library_as_it_is() {
    let catalog = [
        track("a", "1", 1),
        track("b", "1", 1),
        track("x", "1", 1),
        track("y", "1", 1),
    ];
    let mut held = HeldSet::default();
    held.insert("a", "1");
    let mut edits = vec![
        PlanEdit::Pin {
            track_ids: ids(&["a", "b"]),
            at_ms: 0,
        },
        PlanEdit::Exclude {
            track_ids: ids(&["x"]),
            at_ms: 0,
        },
    ];
    let before = plan(&edits, &held);
    edits.extend(switch_on_for_new_tracks(&catalog, &before));
    let after = plan(&edits, &held);

    assert!(after.auto);
    for id in ["a", "b", "x", "y"] {
        assert_eq!(after.wants(id), before.wants(id), "{id}");
    }
    assert!(after.wants("added later"));

    // "Download everything", later on, brings the rest.
    edits.push(PlanEdit::SwitchOn {
        clear_exclusions: true,
        at_ms: 0,
    });
    let everything = plan(&edits, &held);
    assert!(catalog.iter().all(|track| everything.wants(&track.id)));
}

#[test]
fn edits_from_the_page_become_plan_edits() {
    let parse = |json: &str| -> PlanEdit {
        serde_json::from_str::<DownloadsEdit>(json)
            .unwrap()
            .into_plan_edit()
    };
    assert_eq!(
        parse(r#"{"op":"pin","trackIds":["a","b"]}"#),
        PlanEdit::Pin {
            track_ids: ids(&["a", "b"]),
            at_ms: 0
        }
    );
    assert_eq!(
        parse(r#"{"op":"exclude","trackIds":["a"]}"#),
        PlanEdit::Exclude {
            track_ids: ids(&["a"]),
            at_ms: 0
        }
    );
    assert_eq!(
        parse(r#"{"op":"switchOn","clearExclusions":true}"#),
        PlanEdit::SwitchOn {
            clear_exclusions: true,
            at_ms: 0
        }
    );
    assert_eq!(
        parse(r#"{"op":"switchOff","keep":true}"#),
        PlanEdit::SwitchOff {
            downloaded: SwitchOffChoice::Keep,
            at_ms: 0
        }
    );
    assert_eq!(
        parse(r#"{"op":"switchOff","keep":false}"#),
        PlanEdit::SwitchOff {
            downloaded: SwitchOffChoice::RemoveAll,
            at_ms: 0
        }
    );
}

#[test]
fn the_page_serializes_as_the_ui_reads_it() {
    let page = device_downloads(
        &[track("a", "1", 5)],
        &DownloadPlan::default(),
        &HeldSet::default(),
        &all(),
    );
    let json = serde_json::to_value(&page).unwrap();
    assert_eq!(json["pages"][0]["tracks"][0]["status"], "notDownloaded");
    assert_eq!(json["pages"][0]["tracks"][0]["fileSize"], 5);
    assert_eq!(json["counts"]["outOfDate"], 0);
    assert_eq!(json["switchOn"]["tracksWithExcluded"], 1);
    let query: DownloadsQuery =
        serde_json::from_str(r#"{"status":"outOfDate","ranges":[{"offset":0,"limit":50}]}"#)
            .unwrap();
    assert_eq!(query.status, Some(TrackDownloadStatus::OutOfDate));
    assert_eq!(
        query.ranges,
        [PageRange {
            offset: 0,
            limit: 50
        }]
    );
}

fn insert(
    conn: &Connection,
    source: i64,
    id: &str,
    album_artist: Option<&str>,
    album: &str,
    number: i64,
    size: Option<i64>,
) {
    conn.execute(
        "INSERT INTO tracks (id, title, artist, album, album_artist, track_number,
                             rel_path, date_added, source_id, file_size)
         VALUES (?1, ?1, 'Someone', ?2, ?3, ?4, ?1, '2024-01-01T00:00:00Z', ?5, ?6)",
        params![id, album, album_artist, number, source, size],
    )
    .unwrap();
}

/// The catalog is every track in `Library.db`, in library order, with its
/// audio version as text and an unread size as none.
#[test]
fn the_catalog_reads_library_db_in_library_order() {
    let conn = conn();
    let source = add_user_source(&conn, Path::new("/music"));
    insert(&conn, source, "z2", Some("Zed"), "Last", 2, Some(7));
    insert(&conn, source, "z1", Some("Zed"), "Last", 1, Some(-1));
    // No album artist: sorted by its artist, "Someone".
    insert(&conn, source, "s1", None, "Mid", 1, None);
    insert(&conn, source, "a1", Some("abba"), "First", 1, Some(3));
    conn.execute("UPDATE tracks SET audio_version = 4 WHERE id = 'z2'", [])
        .unwrap();

    let catalog = read_catalog(&conn).unwrap();
    let order: Vec<_> = catalog.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(order, ["a1", "s1", "z1", "z2"]);
    assert_eq!(catalog[3].audio_version, "4");
    assert_eq!(catalog[0].audio_version, "1");
    assert_eq!(catalog[2].file_size, None, "-1 is a size not read yet");
    assert_eq!(catalog[1].file_size, None);
    assert_eq!(catalog[0].file_size, Some(3));
    assert_eq!(catalog[0].artist.as_deref(), Some("Someone"));
}
