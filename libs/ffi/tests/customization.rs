//! The customization cache through the bindings' API, as the app drives it:
//! store a response, stream its files in, show what is complete.

use serde_json::{json, Value};
use spiral_core::{
    builtin_theme, capabilities_json, CustomizationCache, CustomizationState, DeviceCapabilities,
    SlotReportState, SpiralError, ThemeAppearance, MAX_CACHE_BYTES,
};
use spiral_sync::FileHash;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

const SCRIPT: &[u8] = b"export default () => {};";
const SCRIPT_2: &[u8] = b"export default () => { draw(); };";

fn renders(kinds: &[(&str, u32)]) -> DeviceCapabilities {
    DeviceCapabilities {
        kinds: kinds
            .iter()
            .map(|(kind, major)| ((*kind).to_owned(), vec![*major]))
            .collect::<HashMap<_, _>>(),
        fonts: vec!["inter".into(), "rubik".into()],
    }
}

fn everything() -> DeviceCapabilities {
    renders(&[("theme", 1), ("visualizer", 1)])
}

fn open(dir: &TempDir, capabilities: DeviceCapabilities) -> Arc<CustomizationCache> {
    CustomizationCache::open(dir.path().to_str().unwrap().to_owned(), capabilities).unwrap()
}

fn hash(bytes: &[u8]) -> String {
    FileHash::of(bytes).to_string()
}

fn theme() -> Value {
    json!({
        "slot": "appearance", "kind": "theme@1",
        "item": { "id": "spiral.theme.sprig-dark", "version": "1.0.0", "name": "Sprig Dark" },
        "payload": { "tokens": { "color-bg": "#1a1c12" }, "font": "rubik" },
        "files": [],
    })
}

fn visualizer(files: Value) -> Value {
    json!({
        "slot": "visualizer", "kind": "visualizer@1",
        "item": { "id": "spiral.visualizer.wave", "version": "1.0.0", "name": "Wave" },
        "payload": { "children": [{ "kind": "canvas", "entry": "index.js" }] },
        "files": files,
    })
}

fn script(bytes: &[u8]) -> Value {
    json!({ "path": "index.js", "sha256": hash(bytes), "size": bytes.len(), "type": "text/javascript" })
}

fn response(revision: u64, slots: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({ "revision": revision, "slots": slots })).unwrap()
}

fn kinds(state: &CustomizationState) -> Vec<&str> {
    state.slots.iter().map(|s| s.kind.as_str()).collect()
}

/// Streams `bytes` in as the app would, in small pieces.
fn stream_in(cache: &CustomizationCache, bytes: &[u8]) -> Result<CustomizationState, SpiralError> {
    let download = cache.begin_download(hash(bytes))?;
    for chunk in bytes.chunks(7) {
        download.write(chunk.to_vec())?;
    }
    download.finish()
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn rejected(result: Result<impl std::fmt::Debug, SpiralError>) {
    match result {
        Err(SpiralError::FileRejected { .. }) => {}
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_new_cache_shows_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let state = open(&dir, everything()).state();
    assert_eq!(state.revision, None);
    assert!(state.slots.is_empty());
    assert!(state.missing.is_empty());
}

#[test]
fn a_slot_shows_once_its_files_are_here() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, everything());
    let state = cache
        .store_response_json(response(
            4,
            vec![theme(), visualizer(json!([script(SCRIPT)]))],
        ))
        .unwrap();
    assert_eq!(state.revision, Some(4));
    // A theme has no files, so it shows at once.
    assert_eq!(kinds(&state), ["theme@1"]);
    let payload: Value = serde_json::from_str(&state.slots[0].payload_json).unwrap();
    assert_eq!(payload["font"], "rubik");
    assert_eq!(state.missing.len(), 1);
    assert_eq!(state.missing[0].sha256, hash(SCRIPT));
    assert_eq!(state.missing[0].media_type, "text/javascript");

    let state = stream_in(&cache, SCRIPT).unwrap();
    assert_eq!(kinds(&state), ["theme@1", "visualizer@1"]);
    assert!(state.missing.is_empty());
    let file = &state.slots[1].files[0];
    assert_eq!(file.path, "index.js");
    assert_eq!(std::fs::read(&file.local_path).unwrap(), SCRIPT);
    // Stored by its hash alone.
    assert_eq!(
        Path::new(&file.local_path).file_name().unwrap(),
        hash(SCRIPT).as_str()
    );
    assert!(entries(&dir.path().join("tmp")).is_empty());
}

#[test]
fn a_download_whose_hash_is_not_its_name_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, everything());
    cache
        .store_response_json(response(1, vec![visualizer(json!([script(SCRIPT)]))]))
        .unwrap();
    // The declared size, other bytes.
    let other = vec![b'x'; SCRIPT.len()];
    let download = cache.begin_download(hash(SCRIPT)).unwrap();
    download.write(other).unwrap();
    rejected(download.finish());
    assert!(entries(&dir.path().join("files")).is_empty());
    assert!(entries(&dir.path().join("tmp")).is_empty());
    assert!(cache.state().slots.is_empty());
    // It can be tried again.
    assert!(stream_in(&cache, SCRIPT).is_ok());
}

#[test]
fn a_body_past_its_declared_size_stops_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, everything());
    cache
        .store_response_json(response(1, vec![visualizer(json!([script(SCRIPT)]))]))
        .unwrap();
    // Whatever the transport said, the slot's size is the cap.
    let download = cache.begin_download(hash(SCRIPT)).unwrap();
    download.write(SCRIPT.to_vec()).unwrap();
    rejected(download.write(vec![b' ']));
    assert!(entries(&dir.path().join("tmp")).is_empty());
    // It is over: nothing more is taken.
    rejected(download.write(vec![b' ']));
    rejected(download.finish());
    assert!(entries(&dir.path().join("files")).is_empty());
}

#[test]
fn a_body_shorter_than_declared_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, everything());
    cache
        .store_response_json(response(1, vec![visualizer(json!([script(SCRIPT)]))]))
        .unwrap();
    // A transport whose length said the body was whole when it wasn't.
    let download = cache.begin_download(hash(SCRIPT)).unwrap();
    download.write(SCRIPT[..5].to_vec()).unwrap();
    rejected(download.finish());
    assert!(entries(&dir.path().join("files")).is_empty());
    assert!(entries(&dir.path().join("tmp")).is_empty());
}

#[test]
fn a_file_the_response_does_not_name_is_not_taken() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, everything());
    cache
        .store_response_json(response(1, vec![visualizer(json!([script(SCRIPT)]))]))
        .unwrap();
    for sha256 in [
        hash(b"other"),
        "nope".into(),
        hash(SCRIPT).to_uppercase(),
        format!("../{}", &hash(SCRIPT)[3..]),
    ] {
        match cache.begin_download(sha256.clone()) {
            Err(SpiralError::FileNotWanted { .. }) => {}
            other => panic!("{sha256}: {:?}", other.map(|_| ())),
        }
    }
}

#[test]
fn the_device_drops_slots_it_cannot_render_or_whose_files_break_limits() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, renders(&[("theme", 1)]));
    let svg =
        json!([{ "path": "a.svg", "sha256": hash(b"<svg/>"), "size": 6, "type": "image/svg+xml" }]);
    let huge = json!([{ "path": "index.js", "sha256": hash(SCRIPT), "size": 600 * 1024, "type": "text/javascript" }]);
    let mut svg_theme = theme();
    svg_theme["files"] = svg.clone();
    let mut future = theme();
    future["kind"] = json!("theme@2");
    let state = cache
        .store_response_json(response(
            1,
            vec![
                future,
                theme(),
                svg_theme,
                visualizer(json!([script(SCRIPT)])),
                json!({ "slot": "broken", "kind": "theme@1" }),
            ],
        ))
        .unwrap();
    assert_eq!(kinds(&state), ["theme@1"]);
    assert!(state.missing.is_empty());

    // With visualizers, still none over their limits.
    let cache = open(&dir, everything());
    let state = cache
        .store_response_json(response(2, vec![visualizer(huge), visualizer(svg)]))
        .unwrap();
    assert!(state.slots.is_empty());
    assert!(state.missing.is_empty());
    assert!(matches!(
        cache.begin_download(hash(SCRIPT)),
        Err(SpiralError::FileNotWanted { .. })
    ));
}

#[test]
fn a_new_revision_keeps_the_old_slot_on_show_until_its_files_are_here() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, everything());
    cache
        .store_response_json(response(1, vec![visualizer(json!([script(SCRIPT)]))]))
        .unwrap();
    stream_in(&cache, SCRIPT).unwrap();

    let state = cache
        .store_response_json(response(2, vec![visualizer(json!([script(SCRIPT_2)]))]))
        .unwrap();
    assert_eq!(state.revision, Some(2));
    assert_eq!(
        state.slots[0].revision, 1,
        "the old one, while the new downloads"
    );
    assert_eq!(state.missing[0].sha256, hash(SCRIPT_2));
    assert_eq!(entries(&dir.path().join("files")), [hash(SCRIPT)]);

    let state = stream_in(&cache, SCRIPT_2).unwrap();
    assert_eq!(state.slots[0].revision, 2);
    // The old file goes once nothing names it.
    assert_eq!(entries(&dir.path().join("files")), [hash(SCRIPT_2)]);

    // A slot the host stops sending goes, with its files.
    let state = cache
        .store_response_json(response(3, vec![theme()]))
        .unwrap();
    assert_eq!(kinds(&state), ["theme@1"]);
    assert!(entries(&dir.path().join("files")).is_empty());
}

#[test]
fn a_download_that_finishes_after_its_slot_left_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, everything());
    cache
        .store_response_json(response(1, vec![visualizer(json!([script(SCRIPT)]))]))
        .unwrap();
    let download = cache.begin_download(hash(SCRIPT)).unwrap();
    download.write(SCRIPT.to_vec()).unwrap();
    cache
        .store_response_json(response(2, vec![theme()]))
        .unwrap();
    let state = download.finish().unwrap();
    assert_eq!(kinds(&state), ["theme@1"]);
    assert!(entries(&dir.path().join("files")).is_empty());
}

#[test]
fn the_cache_is_there_at_the_next_launch() {
    let dir = tempfile::tempdir().unwrap();
    {
        let cache = open(&dir, everything());
        cache
            .store_response_json(response(
                5,
                vec![theme(), visualizer(json!([script(SCRIPT)]))],
            ))
            .unwrap();
        stream_in(&cache, SCRIPT).unwrap();
        // A download the app never finished.
        let unfinished = cache.begin_download(hash(SCRIPT)).unwrap();
        unfinished.write(SCRIPT[..3].to_vec()).unwrap();
        std::mem::forget(unfinished);
    }
    // Strays: a file nothing names, and one whose size is wrong.
    std::fs::write(dir.path().join("files").join(hash(b"stray")), b"stray").unwrap();
    std::fs::write(dir.path().join("files").join("not-a-hash"), b"?").unwrap();

    let cache = open(&dir, everything());
    let state = cache.state();
    assert_eq!(state.revision, Some(5));
    assert_eq!(kinds(&state), ["theme@1", "visualizer@1"]);
    assert!(entries(&dir.path().join("tmp")).is_empty());
    assert_eq!(entries(&dir.path().join("files")), [hash(SCRIPT)]);

    // An app that no longer renders visualizers drops the slot and its file.
    let cache = open(&dir, renders(&[("theme", 1)]));
    assert_eq!(kinds(&cache.state()), ["theme@1"]);
    assert!(entries(&dir.path().join("files")).is_empty());
}

#[test]
fn a_cached_file_cut_short_is_fetched_again() {
    let dir = tempfile::tempdir().unwrap();
    {
        let cache = open(&dir, everything());
        cache
            .store_response_json(response(1, vec![visualizer(json!([script(SCRIPT)]))]))
            .unwrap();
        stream_in(&cache, SCRIPT).unwrap();
    }
    std::fs::write(dir.path().join("files").join(hash(SCRIPT)), b"cut").unwrap();
    let state = open(&dir, everything()).state();
    assert!(state.slots.is_empty());
    assert_eq!(state.missing[0].sha256, hash(SCRIPT));
}

#[test]
fn a_state_file_that_does_not_read_starts_again() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("customization.json"), b"{ not json").unwrap();
    let state = open(&dir, everything()).state();
    assert_eq!(state.revision, None);
}

#[test]
fn a_response_that_does_not_read_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, everything());
    cache
        .store_response_json(response(1, vec![theme()]))
        .unwrap();
    for bad in [&b"[]"[..], b"{}", b"not json"] {
        assert!(matches!(
            cache.store_response_json(bad.to_vec()),
            Err(SpiralError::InvalidResponse { .. })
        ));
    }
    assert_eq!(kinds(&cache.state()), ["theme@1"]);
}

#[test]
fn downloads_in_progress_count_against_the_cache_size() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(&dir, everything());
    let video = 64 * 1024 * 1024u64;
    let file = json!([{ "path": "assets/clip.webm", "sha256": hash(b"clip"), "size": video, "type": "video/webm" }]);
    cache
        .store_response_json(response(1, vec![visualizer(file)]))
        .unwrap();
    let fits = usize::try_from(MAX_CACHE_BYTES / video).unwrap();
    let mut downloads: Vec<_> = (0..fits)
        .map(|_| cache.begin_download(hash(b"clip")).unwrap())
        .collect();
    assert!(matches!(
        cache.begin_download(hash(b"clip")),
        Err(SpiralError::CacheFull)
    ));
    // Cancelling one, or dropping one unfinished, gives its room back.
    downloads.pop().unwrap().cancel();
    let again = cache.begin_download(hash(b"clip")).unwrap();
    assert!(matches!(
        cache.begin_download(hash(b"clip")),
        Err(SpiralError::CacheFull)
    ));
    drop(again);
    assert!(cache.begin_download(hash(b"clip")).is_ok());
    drop(downloads);
    assert!(entries(&dir.path().join("tmp")).is_empty());
}

#[test]
fn capabilities_are_the_hellos_json() {
    let json: Value = serde_json::from_str(&capabilities_json(renders(&[("theme", 1)]))).unwrap();
    assert_eq!(
        json,
        json!({ "kinds": { "theme": [1] }, "fonts": ["inter", "rubik"] })
    );
}

fn paper(accent: &str) -> Value {
    json!({
        "slot": "appearance", "kind": "theme@1",
        "item": { "id": "acme.theme.paper", "version": "1.0.0", "name": "Paper" },
        "payload": {
            "tokens": {
                "color-bg": "#f7f3ea", "color-text-primary": "#2a2620",
                "color-accent": accent, "color-danger": "#b3261e",
            },
            "font": "inter",
        },
    })
}

#[test]
fn the_appearance_is_built_in_until_the_host_sends_one() {
    let dir = TempDir::new().unwrap();
    let cache = open(&dir, everything());
    assert_eq!(cache.appearance(), builtin_theme());
}

#[test]
fn the_hosts_theme_shows_and_lasts_a_relaunch() {
    let dir = TempDir::new().unwrap();
    let cache = open(&dir, everything());
    cache
        .store_response_json(response(3, vec![paper("#b8501e")]))
        .unwrap();
    let theme = cache.appearance();
    assert!(theme.from_host);
    assert_eq!(theme.item_name, "Paper");
    assert_eq!(theme.palette.appearance, ThemeAppearance::Light);
    assert_eq!(theme.report.unwrap().state, SlotReportState::Shown);
    drop(cache);
    assert_eq!(open(&dir, everything()).appearance().item_name, "Paper");
}

#[test]
fn a_theme_that_doesnt_check_out_shows_sprig_dark_and_says_why() {
    let dir = TempDir::new().unwrap();
    let cache = open(&dir, everything());
    cache
        .store_response_json(response(4, vec![paper("tomato")]))
        .unwrap();
    let theme = cache.appearance();
    assert!(!theme.from_host);
    assert_eq!(theme.palette, builtin_theme().palette);
    let report = theme.report.unwrap();
    assert_eq!(report.state, SlotReportState::Fallback);
    assert!(report.detail.unwrap().contains("color-accent"));
}
