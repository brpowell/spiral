//! The JSON shape of the protocol, pinned. Clients in other languages read
//! these documents, so a change here is a protocol change.

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use spiral_sync::*;

/// `value` serializes to `expected` and reads back as itself.
fn pins<T>(value: &T, expected: Value)
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    assert_eq!(serde_json::to_value(value).unwrap(), expected);
    let back: T = serde_json::from_value(expected).unwrap();
    assert_eq!(&back, value);
}

fn track() -> Track {
    Track {
        id: "0192f0c4-0000-7000-8000-000000000001".into(),
        title: "Song".into(),
        artist: Some("Artist".into()),
        album: Some("Album".into()),
        album_artist: None,
        track_number: Some(3),
        total_tracks: Some(12),
        disc_number: None,
        total_discs: None,
        year: Some(1999),
        genre: Some("Rock".into()),
        duration_seconds: Some(201.5),
        sample_rate: Some(44100),
        bitrate: Some(320),
        codec: Some("mp3".into()),
        date_added: "2026-11-01T12:00:00+00:00".into(),
        recording_mbid: None,
        release_mbid: None,
        artist_mbids: vec!["a-mbid".into()],
        album_artist_mbids: vec![],
        file_size: Some(8_000_000),
        file_mtime_ms: Some(1_700_000_000_000),
        audio_version: "2".into(),
    }
}

fn art_link(owner: &str, kind: &str) -> ArtLink {
    ArtLink {
        owner: owner.into(),
        kind: kind.into(),
        artwork: ArtworkInfo {
            hash: "ab12".into(),
            mime: "image/jpeg".into(),
            width: Some(600),
            height: None,
            byte_size: 51_200,
        },
    }
}

#[test]
fn host_state_and_cursor() {
    pins(
        &HostState {
            library_id: LibraryId::new("lib"),
            rev: Rev(7),
            oldest_rev: Rev::ZERO,
        },
        json!({ "library_id": "lib", "rev": 7, "oldest_rev": 0 }),
    );
    pins(
        &SyncCursor {
            library_id: LibraryId::new("lib"),
            rev: Rev(7),
        },
        json!({ "library_id": "lib", "rev": 7 }),
    );
}

#[test]
fn records_are_tagged_with_their_entity() {
    pins(
        &Record::Track(track()),
        json!({
            "entity": "track",
            "id": "0192f0c4-0000-7000-8000-000000000001",
            "title": "Song",
            "artist": "Artist",
            "album": "Album",
            "album_artist": null,
            "track_number": 3,
            "total_tracks": 12,
            "disc_number": null,
            "total_discs": null,
            "year": 1999,
            "genre": "Rock",
            "duration_seconds": 201.5,
            "sample_rate": 44100,
            "bitrate": 320,
            "codec": "mp3",
            "date_added": "2026-11-01T12:00:00+00:00",
            "recording_mbid": null,
            "release_mbid": null,
            "artist_mbids": ["a-mbid"],
            "album_artist_mbids": [],
            "file_size": 8000000,
            "file_mtime_ms": 1700000000000i64,
            "audio_version": "2",
        }),
    );
    pins(
        &Record::ArtistArtwork(art_link("ac/dc", "portrait")),
        json!({
            "entity": "artist_artwork",
            "owner": "ac/dc",
            "kind": "portrait",
            "artwork": {
                "hash": "ab12",
                "mime": "image/jpeg",
                "width": 600,
                "height": null,
                "byte_size": 51200,
            },
        }),
    );
    pins(
        &Record::PlaylistTrack(PlaylistTrack {
            playlist_id: "p1".into(),
            track_id: "t1".into(),
            position: "a0".into(),
        }),
        json!({ "entity": "playlist_track", "playlist_id": "p1", "track_id": "t1", "position": "a0" }),
    );
    pins(
        &Record::GenreSetting(GenreSetting {
            genre_key: "jazz".into(),
            background_kind: Some("color".into()),
            background_start: Some("#112233".into()),
            background_end: None,
        }),
        json!({
            "entity": "genre_setting",
            "genre_key": "jazz",
            "background_kind": "color",
            "background_start": "#112233",
            "background_end": null,
        }),
    );
}

#[test]
fn every_record_kind_round_trips() {
    let records = [
        Record::Track(track()),
        Record::Playlist(Playlist {
            id: "p1".into(),
            title: "Mix".into(),
            description: None,
            date_created: "2026-11-01T12:00:00+00:00".into(),
            position: "a0".into(),
            image_mode: "generated".into(),
            cover_background: Some("#000".into()),
            cover_background_end: None,
            cover_icon: Some("star".into()),
        }),
        Record::PlaylistTrack(PlaylistTrack {
            playlist_id: "p1".into(),
            track_id: "t1".into(),
            position: "a0".into(),
        }),
        Record::TrackLyrics(TrackLyrics {
            track_id: "t1".into(),
            format: "synced".into(),
            source: Some("lrclib".into()),
            lines_json: r#"[{"t":0,"text":"la"}]"#.into(),
            plain_text: "la".into(),
        }),
        Record::TrackArtwork(art_link("t1", "front")),
        Record::ArtistArtwork(art_link("a:b", "portrait")),
        Record::PlaylistArtwork(art_link("p1", "cover")),
        Record::GenreSetting(GenreSetting {
            genre_key: "jazz".into(),
            background_kind: None,
            background_start: None,
            background_end: None,
        }),
    ];
    let mut seen = Vec::new();
    for record in records {
        let value = serde_json::to_value(&record).unwrap();
        assert_eq!(value["entity"], record.entity().as_str());
        let back: Record = serde_json::from_value(value).unwrap();
        assert_eq!(back, record);
        seen.push(record.entity());
    }
    assert_eq!(seen, Entity::ALL, "one record per entity, in order");
}

#[test]
fn keys_are_tagged_with_their_entity() {
    pins(
        &RecordKey::PlaylistTrack {
            playlist_id: "p1".into(),
            track_id: "t1".into(),
        },
        json!({ "entity": "playlist_track", "playlist_id": "p1", "track_id": "t1" }),
    );
    pins(
        &RecordKey::TrackArtwork {
            owner: "t1".into(),
            kind: "front".into(),
        },
        json!({ "entity": "track_artwork", "owner": "t1", "kind": "front" }),
    );
}

#[test]
fn snapshot_lists_every_record_kind() {
    pins(
        &Snapshot {
            library_id: LibraryId::new("lib"),
            rev: Rev(3),
            tracks: vec![],
            playlists: vec![],
            playlist_tracks: vec![],
            track_lyrics: vec![],
            track_artwork: vec![art_link("t1", "front")],
            artist_artwork: vec![],
            playlist_artwork: vec![],
            genre_settings: vec![],
        },
        json!({
            "library_id": "lib",
            "rev": 3,
            "tracks": [],
            "playlists": [],
            "playlist_tracks": [],
            "track_lyrics": [],
            "track_artwork": [{
                "owner": "t1",
                "kind": "front",
                "artwork": { "hash": "ab12", "mime": "image/jpeg", "width": 600, "height": null, "byte_size": 51200 },
            }],
            "artist_artwork": [],
            "playlist_artwork": [],
            "genre_settings": [],
        }),
    );
}

#[test]
fn changes_response_carries_changes_or_a_resnapshot() {
    let set = ChangeSet {
        library_id: LibraryId::new("lib"),
        since: Rev(2),
        rev: Rev(5),
        changes: vec![
            Change::Upsert {
                rev: Rev(3),
                record: Record::PlaylistTrack(PlaylistTrack {
                    playlist_id: "p1".into(),
                    track_id: "t1".into(),
                    position: "a0".into(),
                }),
            },
            Change::Delete {
                rev: Rev(5),
                key: RecordKey::Track { id: "t2".into() },
            },
        ],
    };
    assert_eq!(set.cursor().rev, Rev(5));
    assert_eq!(set.changes[1].key(), RecordKey::Track { id: "t2".into() });
    pins(
        &ChangesResponse::Changes(set),
        json!({
            "type": "changes",
            "library_id": "lib",
            "since": 2,
            "rev": 5,
            "changes": [
                {
                    "op": "upsert",
                    "rev": 3,
                    "record": { "entity": "playlist_track", "playlist_id": "p1", "track_id": "t1", "position": "a0" },
                },
                { "op": "delete", "rev": 5, "key": { "entity": "track", "id": "t2" } },
            ],
        }),
    );
    pins(
        &ChangesResponse::Resnapshot {
            reason: ResnapshotReason::ClientAhead,
            host: HostState {
                library_id: LibraryId::new("lib"),
                rev: Rev(4),
                oldest_rev: Rev::ZERO,
            },
        },
        json!({
            "type": "resnapshot",
            "reason": "client_ahead",
            "host": { "library_id": "lib", "rev": 4, "oldest_rev": 0 },
        }),
    );
}

#[test]
fn sync_actions_and_reasons() {
    pins(&SyncAction::UpToDate, json!({ "action": "up_to_date" }));
    pins(
        &SyncAction::FetchChanges { since: Rev(9) },
        json!({ "action": "fetch_changes", "since": 9 }),
    );
    for (reason, name) in [
        (ResnapshotReason::NeverSynced, "never_synced"),
        (ResnapshotReason::DifferentLibrary, "different_library"),
        (ResnapshotReason::ClientAhead, "client_ahead"),
        (ResnapshotReason::Compacted, "compacted"),
    ] {
        pins(
            &SyncAction::Resnapshot { reason },
            json!({ "action": "resnapshot", "reason": name }),
        );
    }
}

#[test]
fn pairing_request_and_response() {
    // 32 bytes of 0x09 as unpadded base64url.
    let secret = "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk";
    pins(
        &PairRequest {
            secret: PairingSecret::from_bytes([9; 32]),
            device_name: "Bryan's iPhone".into(),
            nonce: PairingNonce::from_bytes([7; 32]),
            install_id: DeviceInstallId::new("6c9e1d2a-4b7f-4e3a-9c1d-2f8e7a6b5c4d"),
        },
        json!({
            "secret": secret,
            "device_name": "Bryan's iPhone",
            // 32 bytes of 0x07.
            "nonce": "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc",
            "install_id": "6c9e1d2a-4b7f-4e3a-9c1d-2f8e7a6b5c4d",
        }),
    );
    pins(
        &PairResponse {
            device_id: "0193a000-0000-7000-8000-000000000001".into(),
            token: "token".into(),
            library_id: LibraryId::new("lib"),
            host_name: "Studio Mac".into(),
        },
        json!({
            "device_id": "0193a000-0000-7000-8000-000000000001",
            "token": "token",
            "library_id": "lib",
            "host_name": "Studio Mac",
        }),
    );
}

#[test]
fn a_pairing_request_may_leave_out_the_install_id() {
    let body = json!({
        "secret": "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk",
        "device_name": "x",
        "nonce": "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc",
    });
    let request: PairRequest = serde_json::from_value(body.clone()).unwrap();
    assert_eq!(request.install_id, None);
    // And says nothing of it when it has none.
    assert_eq!(serde_json::to_value(&request).unwrap(), body);
}

#[test]
fn a_pairing_request_needs_a_well_formed_install_id() {
    let too_long = "a".repeat(MAX_INSTALL_ID_BYTES + 1);
    for install_id in [
        json!(""),
        json!("has space"),
        json!("slash/"),
        json!("é"),
        json!(too_long),
        json!(7),
    ] {
        let body = json!({
            "secret": "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk",
            "device_name": "x",
            "nonce": "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc",
            "install_id": install_id,
        });
        assert!(
            serde_json::from_value::<PairRequest>(body.clone()).is_err(),
            "{body}"
        );
    }
    let longest = "a".repeat(MAX_INSTALL_ID_BYTES);
    assert!(DeviceInstallId::new(&longest).is_some());
    assert!(DeviceInstallId::new("AZaz09-_").is_some());
}

#[test]
fn a_malformed_pairing_secret_is_rejected() {
    for secret in [
        json!(""),
        json!("short"),
        json!("CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk="),
        json!("CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQ+"),
        json!(42),
    ] {
        let body = json!({ "secret": secret, "device_name": "x", "nonce": "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc" });
        assert!(
            serde_json::from_value::<PairRequest>(body.clone()).is_err(),
            "{body}"
        );
    }
}

#[test]
fn a_pairing_request_needs_a_well_formed_nonce() {
    let secret = "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk";
    for nonce in [None, Some(json!("short")), Some(json!(7))] {
        let mut body = json!({ "secret": secret, "device_name": "x" });
        if let Some(nonce) = nonce {
            body["nonce"] = nonce;
        }
        assert!(
            serde_json::from_value::<PairRequest>(body.clone()).is_err(),
            "{body}"
        );
    }
}

/// The claim's answer and the wait's request.
#[test]
fn pairing_claim_and_wait() {
    // 32 bytes of 0x03 and of 0x05.
    let attempt = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM";
    let host_nonce = "BQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQU";
    pins(
        &PairClaimResponse {
            attempt: PairingAttempt::from_bytes([3; 32]),
            host_nonce: PairingNonce::from_bytes([5; 32]),
        },
        json!({ "attempt": attempt, "host_nonce": host_nonce }),
    );
    pins(
        &PairWaitRequest {
            secret: PairingSecret::from_bytes([9; 32]),
            attempt: PairingAttempt::from_bytes([3; 32]),
        },
        json!({
            "secret": "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk",
            "attempt": attempt,
        }),
    );
    for attempt in [json!("short"), json!(format!("{attempt}=")), json!(3)] {
        let body = json!({
            "secret": "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk",
            "attempt": attempt,
        });
        assert!(
            serde_json::from_value::<PairWaitRequest>(body.clone()).is_err(),
            "{body}"
        );
    }
    // The attempt id stays out of logs.
    assert!(!format!("{:?}", PairingAttempt::from_bytes([3; 32])).contains(attempt));
}

/// Pins the check code, so every client works it out the same way. The
/// iOS app's tests use the same values.
#[test]
fn the_check_code_is_pinned() {
    let secret = PairingSecret::from_bytes([9; 32]);
    let code = pairing_check_code(
        &secret,
        &PairingNonce::from_bytes([7; 32]),
        &PairingNonce::from_bytes([5; 32]),
    );
    assert_eq!(code, "1166");
    assert_eq!(PAIRING_CHECK_CONTEXT, b"spiral pairing check v2");
    // A different nonce on either side, a different code.
    assert_eq!(
        pairing_check_code(
            &secret,
            &PairingNonce::from_bytes([8; 32]),
            &PairingNonce::from_bytes([5; 32]),
        ),
        "6272"
    );
    assert_eq!(
        pairing_check_code(
            &secret,
            &PairingNonce::from_bytes([7; 32]),
            &PairingNonce::from_bytes([6; 32]),
        ),
        "6551"
    );
}

#[test]
fn a_track_from_a_host_without_audio_versions_reads_as_empty() {
    let mut body = serde_json::to_value(track()).unwrap();
    body.as_object_mut().unwrap().remove("audio_version");
    let read: Track = serde_json::from_value(body).unwrap();
    assert_eq!(read.audio_version, "");
    assert_eq!(
        read,
        Track {
            audio_version: String::new(),
            ..track()
        }
    );
}

#[test]
fn device_hello_with_and_without_downloads() {
    pins(
        &DeviceHello {
            device_name: "iPhone".into(),
            supports_downloads: true,
            free_bytes: Some(64_000_000_000),
            total_bytes: Some(128_000_000_000),
            shape: Some(DeviceShape {
                kind: DeviceKind::Phone,
                screen: [1206, 2622],
                front: DeviceFront::Pill,
            }),
            capabilities: Some(Capabilities {
                kinds: [
                    ("theme".into(), [1].into()),
                    ("visualizer".into(), [1].into()),
                ]
                .into(),
                fonts: ["inter".into(), "rubik".into()].into(),
            }),
        },
        json!({
            "device_name": "iPhone",
            "supports_downloads": true,
            "free_bytes": 64000000000u64,
            "total_bytes": 128000000000u64,
            "shape": { "kind": "phone", "screen": [1206, 2622], "front": "pill" },
            "capabilities": {
                "kinds": { "theme": [1], "visualizer": [1] },
                "fonts": ["inter", "rubik"],
            },
        }),
    );
    // An older client sends only its name: no downloads, storage unknown.
    pins(
        &DeviceHello {
            device_name: "iPhone".into(),
            supports_downloads: false,
            free_bytes: None,
            total_bytes: None,
            shape: None,
            capabilities: None,
        },
        json!({ "device_name": "iPhone" }),
    );
}

#[test]
fn a_device_shape_from_a_newer_client_never_fails_the_hello() {
    let shape = |shape: Value| {
        serde_json::from_value::<DeviceHello>(json!({ "device_name": "iPhone", "shape": shape }))
            .unwrap()
            .shape
    };
    // Values it doesn't know fall back to the generic ones.
    assert_eq!(
        shape(json!({ "kind": "scroll", "screen": [1, 2], "front": "curtain", "fold": {} })),
        Some(DeviceShape {
            kind: DeviceKind::Phone,
            screen: [1, 2],
            front: DeviceFront::Plain,
        })
    );
    // One it can't read is left out.
    for unreadable in [
        json!(null),
        json!("round"),
        json!({ "kind": "phone" }),
        json!({ "kind": "phone", "screen": [-1, 2], "front": "pill" }),
    ] {
        assert_eq!(shape(unreadable), None);
    }
}

#[test]
fn download_plan_body() {
    let mut plan = DownloadPlan {
        auto: true,
        auto_at_ms: 1_700_000_000_000,
        pins_cleared_at_ms: 0,
        exclusions_cleared_at_ms: 5,
        ..DownloadPlan::default()
    };
    plan.tracks.insert(
        "t1".into(),
        TrackOverride {
            state: OverrideState::Pinned,
            at_ms: 7,
        },
    );
    plan.tracks.insert(
        "t2".into(),
        TrackOverride {
            state: OverrideState::Excluded,
            at_ms: 8,
        },
    );
    pins(
        &plan,
        json!({
            "auto": true,
            "auto_at_ms": 1700000000000i64,
            "pins_cleared_at_ms": 0,
            "exclusions_cleared_at_ms": 5,
            "tracks": {
                "t1": { "state": "pinned", "at_ms": 7 },
                "t2": { "state": "excluded", "at_ms": 8 },
            },
        }),
    );
    // A plan that was never edited may leave the times and tracks out.
    let empty: DownloadPlan = serde_json::from_value(json!({ "auto": false })).unwrap();
    assert_eq!(empty, DownloadPlan::default());
}

#[test]
fn plan_patch_carries_every_edit() {
    pins(
        &PlanPatch {
            edits: vec![
                PlanEdit::Pin {
                    track_ids: vec!["t1".into(), "t2".into()],
                    at_ms: 1,
                },
                PlanEdit::Exclude {
                    track_ids: vec!["t3".into()],
                    at_ms: 2,
                },
                PlanEdit::SwitchOn {
                    clear_exclusions: true,
                    at_ms: 3,
                },
                PlanEdit::SwitchOff {
                    downloaded: SwitchOffChoice::Keep,
                    at_ms: 4,
                },
                PlanEdit::SwitchOff {
                    downloaded: SwitchOffChoice::RemoveAll,
                    at_ms: 5,
                },
            ],
        },
        json!({
            "edits": [
                { "op": "pin", "track_ids": ["t1", "t2"], "at_ms": 1 },
                { "op": "exclude", "track_ids": ["t3"], "at_ms": 2 },
                { "op": "switch_on", "clear_exclusions": true, "at_ms": 3 },
                { "op": "switch_off", "downloaded": "keep", "at_ms": 4 },
                { "op": "switch_off", "downloaded": "remove_all", "at_ms": 5 },
            ],
        }),
    );
}

#[test]
fn held_reports_and_answers() {
    let held = |id: &str, v: &str| HeldTrack {
        track_id: id.into(),
        audio_version: v.into(),
    };
    pins(
        &HeldReport::Delta(HeldDelta {
            added: vec![held("t1", "2")],
            removed: vec!["t2".into()],
            hash: "ab".into(),
        }),
        json!({
            "type": "delta",
            "added": [{ "track_id": "t1", "audio_version": "2" }],
            "removed": ["t2"],
            "hash": "ab",
        }),
    );
    pins(
        &HeldReport::Inventory(HeldInventory {
            held: vec![held("t1", "2"), held("t3", "1")],
        }),
        json!({
            "type": "inventory",
            "held": [
                { "track_id": "t1", "audio_version": "2" },
                { "track_id": "t3", "audio_version": "1" },
            ],
        }),
    );
    pins(&HeldReportResponse::Ok, json!({ "status": "ok" }));
    pins(
        &HeldReportResponse::InventoryNeeded,
        json!({ "status": "inventory_needed" }),
    );
}

#[test]
fn a_held_set_round_trips_through_an_inventory_and_a_delta() {
    let mut device = HeldSet::new();
    device.insert("t1", "1");
    device.insert("t2", "1");
    let mut host = device.to_inventory().into_set();
    assert_eq!(host.hash(), device.hash());

    // Replaced audio for t1, t2 removed, t3 added.
    device.insert("t1", "2");
    device.remove("t2");
    device.insert("t3", "1");
    let delta = HeldDelta {
        added: vec![
            HeldTrack {
                track_id: "t1".into(),
                audio_version: "2".into(),
            },
            HeldTrack {
                track_id: "t3".into(),
                audio_version: "1".into(),
            },
        ],
        removed: vec!["t2".into()],
        hash: device.hash(),
    };
    let wire: HeldReport =
        serde_json::from_value(serde_json::to_value(HeldReport::Delta(delta)).unwrap()).unwrap();
    let HeldReport::Delta(delta) = wire else {
        panic!("expected a delta");
    };
    host.apply_delta(&delta);
    assert_eq!(host.hash(), delta.hash);
    assert_eq!(host, device);
}

#[test]
fn capabilities_from_a_newer_client_never_fail_the_hello() {
    let capabilities = |capabilities: Value| {
        serde_json::from_value::<DeviceHello>(
            json!({ "device_name": "iPhone", "capabilities": capabilities }),
        )
        .unwrap()
        .capabilities
    };
    // Kinds and fields it doesn't know are kept or ignored.
    assert_eq!(
        capabilities(json!({ "kinds": { "theme": [1, 2], "hologram": [1] }, "haptics": true })),
        Some(Capabilities {
            kinds: [
                ("theme".into(), [1, 2].into()),
                ("hologram".into(), [1].into())
            ]
            .into(),
            fonts: Default::default(),
        })
    );
    assert_eq!(capabilities(json!({})), Some(Capabilities::default()));
    // One it can't read is left out.
    for unreadable in [
        json!(null),
        json!("all"),
        json!({ "kinds": ["theme"] }),
        json!({ "kinds": { "theme": ["1"] } }),
        json!({ "fonts": "inter" }),
    ] {
        assert_eq!(capabilities(unreadable.clone()), None, "{unreadable}");
    }
}

fn file_hash(byte: char) -> FileHash {
    FileHash::parse(&byte.to_string().repeat(64)).unwrap()
}

fn customization() -> CustomizationResponse {
    CustomizationResponse {
        revision: CustomizationRevision(42),
        slots: vec![
            Slot {
                slot: APPEARANCE_SLOT.into(),
                kind: SlotKind::theme(),
                item: SlotItem {
                    id: ItemId::new("spiral", "theme", "sprig-dark"),
                    version: "1.2.0".into(),
                    name: "Sprig Dark".into(),
                },
                payload: json!({
                    "tokens": { "color-bg": "#1a1c12", "color-accent": "#96c836" },
                    "font": "rubik",
                }),
                files: vec![],
            },
            Slot {
                slot: VISUALIZER_SLOT.into(),
                kind: SlotKind::visualizer(),
                item: SlotItem {
                    id: ItemId::new("spiral", "visualizer", "wave"),
                    version: "1.0.0".into(),
                    name: "Wave".into(),
                },
                payload: json!({ "children": [{ "kind": "webgl", "entry": "index.js" }] }),
                files: vec![SlotFile {
                    path: "index.js".into(),
                    sha256: file_hash('a'),
                    size: 8123,
                    media_type: "text/javascript".into(),
                }],
            },
        ],
    }
}

#[test]
fn customization_response() {
    pins(
        &customization(),
        json!({
            "revision": 42,
            "slots": [
                {
                    "slot": "appearance",
                    "kind": "theme@1",
                    "item": { "id": "spiral.theme.sprig-dark", "version": "1.2.0", "name": "Sprig Dark" },
                    "payload": {
                        "tokens": { "color-bg": "#1a1c12", "color-accent": "#96c836" },
                        "font": "rubik",
                    },
                    "files": [],
                },
                {
                    "slot": "visualizer",
                    "kind": "visualizer@1",
                    "item": { "id": "spiral.visualizer.wave", "version": "1.0.0", "name": "Wave" },
                    "payload": { "children": [{ "kind": "webgl", "entry": "index.js" }] },
                    "files": [{
                        "path": "index.js",
                        "sha256": "a".repeat(64),
                        "size": 8123,
                        "type": "text/javascript",
                    }],
                },
            ],
        }),
    );
}

#[test]
fn reads_a_theme_payload() {
    let response = customization();
    let theme = response.slot(APPEARANCE_SLOT).unwrap().theme().unwrap();
    assert_eq!(theme.font, "rubik");
    assert_eq!(theme.tokens["color-bg"], "#1a1c12");
    // Only a theme slot has one.
    assert_eq!(response.slot(VISUALIZER_SLOT).unwrap().theme(), None);
}

#[test]
fn slots_of_unknown_kinds_still_read_and_are_skipped() {
    let mut body = serde_json::to_value(customization()).unwrap();
    body["slots"].as_array_mut().unwrap().extend([
        json!({
            "slot": "appearance",
            "kind": "theme@2",
            "item": { "id": "spiral.theme.sprig-dark", "version": "2.0.0", "name": "Sprig Dark" },
            "payload": { "palette": [1, 2, 3] },
            "files": [],
            "fonts": [],
        }),
        json!({
            "slot": "sounds",
            "kind": "a kind with no major",
            "item": { "id": "spiral.sound.click", "version": "1.0.0", "name": "Click" },
            "payload": null,
        }),
    ]);
    let read: CustomizationResponse = serde_json::from_value(body).unwrap();
    assert_eq!(read.slots.len(), 4);
    assert_eq!(read.slots[3].files, []);

    let phone = Capabilities {
        kinds: [("theme".into(), [1].into())].into(),
        fonts: Default::default(),
    };
    let shown: Vec<_> = read
        .renderable(&phone)
        .map(|slot| slot.kind.as_str())
        .collect();
    assert_eq!(shown, ["theme@1"]);
    assert_eq!(
        read.renderable(&Capabilities::default()).count(),
        0,
        "a device that says nothing renders nothing"
    );
}

#[test]
fn a_slot_that_does_not_read_is_dropped_alone() {
    let mut body = serde_json::to_value(customization()).unwrap();
    let slots = body["slots"].as_array_mut().unwrap();
    // A malformed hash sinks the visualizer slot only.
    slots[1]["files"][0]["sha256"] = json!("AB12");
    slots.extend([
        // Missing its payload.
        json!({
            "slot": "sounds",
            "kind": "sound@1",
            "item": { "id": "spiral.sound.click", "version": "1.0.0", "name": "Click" },
        }),
        // A newer host's shape.
        json!({ "slot": "appearance", "kind": "theme@9", "item": "spiral.theme.x" }),
        json!("not a slot"),
    ]);
    let read: CustomizationResponse = serde_json::from_value(body).unwrap();
    assert_eq!(read.revision, CustomizationRevision(42));
    assert_eq!(read.slots, [customization().slots[0].clone()]);
    assert!(read.slot(APPEARANCE_SLOT).unwrap().theme().is_some());

    // The response itself must still be one.
    for bad in [
        json!({ "revision": 1 }),
        json!({ "revision": 1, "slots": {} }),
        json!({ "slots": [] }),
    ] {
        assert!(
            serde_json::from_value::<CustomizationResponse>(bad.clone()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn file_hashes_are_each_file_once() {
    let mut response = customization();
    let wave = response.slots[1].clone();
    response.slots.push(wave);
    assert_eq!(
        response.file_hashes().into_iter().collect::<Vec<_>>(),
        [&file_hash('a')]
    );
}

#[test]
fn file_hashes_are_canonical_sha256() {
    let hash = FileHash::of(b"hello");
    assert_eq!(
        hash.as_str(),
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
    assert!(hash.matches(b"hello"));
    let mut pieces = FileHasher::new();
    pieces.update(b"he");
    pieces.update(b"");
    pieces.update(b"llo");
    assert_eq!(pieces.finish(), hash);
    assert!(!hash.matches(b"hello!"));
    assert_eq!(FileHash::parse(hash.as_str()), Some(hash.clone()));
    for bad in [
        String::new(),
        "a".repeat(63),
        "a".repeat(65),
        hash.as_str().to_uppercase(),
        format!("{}g", "a".repeat(63)),
        format!("../{}", "a".repeat(61)),
    ] {
        assert_eq!(FileHash::parse(&bad), None, "{bad}");
        assert!(serde_json::from_value::<FileHash>(json!(bad)).is_err());
    }
}

#[test]
fn item_ids_are_effective_ids() {
    assert_eq!(
        ItemId::new("bryan", "theme", "neon").as_str(),
        spk_format::effective_item_id("bryan", "theme", "neon")
    );
}

#[test]
fn slot_kinds_use_the_format_crate_strings() {
    assert_eq!(SlotKind::theme().as_str(), spk_format::THEME_KIND_V1);
    assert_eq!(
        SlotKind::visualizer().as_str(),
        spk_format::VISUALIZER_KIND_V1
    );
    assert_eq!(SlotKind::theme().parts(), Some(("theme", 1)));
    assert_eq!(SlotKind::new("theme").parts(), None);
}

#[test]
fn capabilities_match_kinds_by_type_and_major() {
    let caps = Capabilities {
        kinds: [("theme".into(), [1, 3].into())].into(),
        fonts: ["inter".into()].into(),
    };
    assert!(caps.supports(&SlotKind::theme()));
    assert!(caps.supports(&SlotKind::new("theme@3")));
    assert!(!caps.supports(&SlotKind::new("theme@2")));
    assert!(!caps.supports(&SlotKind::visualizer()));
    assert!(!caps.supports(&SlotKind::new("theme@01")));
    assert!(caps.has_font("inter"));
    assert!(!caps.has_font("rubik"));
}

#[test]
fn customization_status() {
    pins(
        &CustomizationStatus {
            revision: CustomizationRevision(42),
            slots: vec![
                SlotStatus {
                    slot: APPEARANCE_SLOT.into(),
                    item: Some(ItemId::new("spiral", "theme", "sprig-dark")),
                    state: SlotState::Shown,
                    detail: None,
                },
                SlotStatus {
                    slot: VISUALIZER_SLOT.into(),
                    item: Some(ItemId::new("spiral", "visualizer", "wave")),
                    state: SlotState::Failed,
                    detail: Some("visualizer stopped by watchdog".into()),
                },
                SlotStatus {
                    slot: "sounds".into(),
                    item: None,
                    state: SlotState::Fallback,
                    detail: None,
                },
            ],
        },
        json!({
            "revision": 42,
            "slots": [
                { "slot": "appearance", "item": "spiral.theme.sprig-dark", "state": "shown" },
                {
                    "slot": "visualizer",
                    "item": "spiral.visualizer.wave",
                    "state": "failed",
                    "detail": "visualizer stopped by watchdog",
                },
                { "slot": "sounds", "state": "fallback" },
            ],
        }),
    );
    // A state from a newer client reads as unknown.
    let read: SlotStatus =
        serde_json::from_value(json!({ "slot": "appearance", "state": "dimmed" })).unwrap();
    assert_eq!(read.state, SlotState::Unknown);
}

#[test]
fn slots_are_checked_against_their_kind_limits() {
    let response = customization();
    let (theme, wave) = (&response.slots[0], &response.slots[1]);
    assert_eq!(theme.check_limits(), Ok(()));
    assert_eq!(wave.check_limits(), Ok(()));

    // A theme carries no files.
    let mut with_file = theme.clone();
    with_file.files = wave.files.clone();
    assert_eq!(
        with_file.check_limits(),
        Err(LimitError::MediaType {
            path: "index.js".into()
        })
    );

    let limits = SlotKind::visualizer().limits().unwrap();
    let file = |path: &str, size: u64, media_type: &str| SlotFile {
        path: path.into(),
        sha256: file_hash('b'),
        size,
        media_type: media_type.into(),
    };
    let media_max = limits.max_file_bytes("video/webm").unwrap();
    let mut big = wave.clone();
    big.files = vec![file("assets/a.webm", media_max + 1, "video/webm")];
    assert_eq!(
        big.check_limits(),
        Err(LimitError::FileTooLarge {
            path: "assets/a.webm".into()
        })
    );
    // Room for about 20 s of 1080p video.
    big.files = vec![file("assets/clip.mp4", 24_000_000, "video/mp4")];
    assert_eq!(big.check_limits(), Ok(()));
    // Scripts have a cap of their own, the sandbox's: far below the media one.
    let script_max = limits.max_file_bytes("text/javascript").unwrap();
    assert_eq!(script_max, 512 * 1024);
    big.files = vec![file("index.js", script_max, "text/javascript")];
    assert_eq!(big.check_limits(), Ok(()));
    big.files = vec![file("index.js", script_max + 1, "text/javascript")];
    assert_eq!(
        big.check_limits(),
        Err(LimitError::FileTooLarge {
            path: "index.js".into()
        })
    );
    big.files = (0..=limits.max_slot_bytes / media_max)
        .map(|i| file(&format!("assets/{i}.mp4"), media_max, "video/mp4"))
        .collect();
    assert_eq!(big.check_limits(), Err(LimitError::SlotTooLarge));
    big.files = vec![file("assets/x.svg", 10, "image/svg+xml")];
    assert!(matches!(
        big.check_limits(),
        Err(LimitError::MediaType { .. })
    ));

    let mut unknown = wave.clone();
    unknown.kind = SlotKind::new("visualizer@2");
    assert_eq!(unknown.check_limits(), Err(LimitError::UnknownKind));
}

#[test]
fn listens() {
    pins(
        &ListensPage {
            library_id: LibraryId::new("lib"),
            epoch: "e1".into(),
            reset: true,
            seq: 7,
            more: false,
            recording: true,
            listens: vec![ListenRecord {
                id: "l1".into(),
                track_id: "t1".into(),
                started_at: "2026-07-13T12:00:00.000Z".into(),
                ended_at: "2026-07-13T12:03:00.000Z".into(),
                listened_seconds: 180.0,
                track_duration_seconds: Some(200.5),
                completion: "natural_end".into(),
                device_id: Some("d1".into()),
                profile_id: None,
            }],
            devices: vec![ListenDevice {
                id: "d1".into(),
                kind: "phone".into(),
                name: "iPhone".into(),
            }],
        },
        json!({
            "library_id": "lib",
            "epoch": "e1",
            "reset": true,
            "seq": 7,
            "more": false,
            "recording": true,
            "listens": [{
                "id": "l1",
                "track_id": "t1",
                "started_at": "2026-07-13T12:00:00.000Z",
                "ended_at": "2026-07-13T12:03:00.000Z",
                "listened_seconds": 180.0,
                "track_duration_seconds": 200.5,
                "completion": "natural_end",
                "device_id": "d1",
                "profile_id": null,
            }],
            "devices": [{ "id": "d1", "kind": "phone", "name": "iPhone" }],
        }),
    );
    pins(
        &ListenUpload {
            library_id: LibraryId::new("lib"),
            listens: vec![NewListen {
                id: "l1".into(),
                track_id: "t1".into(),
                started_at: "2026-07-13T12:00:00.000Z".into(),
                ended_at: "2026-07-13T12:00:09.000Z".into(),
                listened_seconds: 9.0,
                track_duration_seconds: None,
                completion: "skipped".into(),
            }],
        },
        json!({
            "library_id": "lib",
            "listens": [{
                "id": "l1",
                "track_id": "t1",
                "started_at": "2026-07-13T12:00:00.000Z",
                "ended_at": "2026-07-13T12:00:09.000Z",
                "listened_seconds": 9.0,
                "track_duration_seconds": null,
                "completion": "skipped",
            }],
        }),
    );
    pins(
        &ListenUploadResponse { recording: false },
        json!({ "recording": false }),
    );
}
