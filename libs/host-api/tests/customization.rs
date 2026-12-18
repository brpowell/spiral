//! Customization through the router: capabilities from the hello,
//! `GET /v1/customization`, `GET /v1/files/{sha256}` and the status report.

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use spiral_host_api::{
    router, ApproveEveryDevice, CustomizationFile, CustomizationSource, DeviceAuth, DeviceStore,
    HostApi, HostFuture, HostLibrary, HostLibraryError, Pairing, PairingWindow,
};
use spiral_sync::{
    Capabilities, ChangesResponse, CustomizationResponse, CustomizationRevision,
    CustomizationStatus, FileHash, HostState, ItemId, Slot, SlotFile, SlotItem, SlotKind,
    SlotState, Snapshot, SyncCursor, APPEARANCE_SLOT, VISUALIZER_SLOT,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tokio::sync::watch;
use tower::ServiceExt;

struct NoLibrary;

impl HostLibrary for NoLibrary {
    fn host_state(&self) -> HostFuture<'_, HostState> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }

    fn snapshot(&self) -> HostFuture<'_, Snapshot> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }

    fn changes<'a>(&'a self, _cursor: &'a SyncCursor) -> HostFuture<'a, ChangesResponse> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }
}

/// A host's customization in memory: every slot, whatever the device can
/// render, so the tests see what the API itself drops.
#[derive(Clone)]
struct Source {
    response: Arc<Mutex<CustomizationResponse>>,
    files: Arc<Mutex<HashMap<FileHash, CustomizationFile>>>,
    revisions: Arc<watch::Sender<CustomizationRevision>>,
    /// The capabilities of the last request.
    asked: Arc<Mutex<Option<Capabilities>>>,
}

impl CustomizationSource for Source {
    fn customization<'a>(
        &'a self,
        capabilities: &'a Capabilities,
    ) -> HostFuture<'a, CustomizationResponse> {
        *self.asked.lock().unwrap() = Some(capabilities.clone());
        let response = self.response.lock().unwrap().clone();
        Box::pin(async move { Ok(response) })
    }

    fn revisions(&self) -> watch::Receiver<CustomizationRevision> {
        self.revisions.subscribe()
    }

    fn file<'a>(&'a self, sha256: &'a FileHash) -> HostFuture<'a, Option<CustomizationFile>> {
        let file = self.files.lock().unwrap().get(sha256).cloned();
        Box::pin(async move { Ok(file) })
    }
}

struct Host {
    dir: TempDir,
    devices: Arc<DeviceStore>,
    source: Source,
    app: Router,
    token: String,
}

const SCRIPT: &[u8] = b"export default () => {};";

fn theme_slot() -> Slot {
    Slot {
        slot: APPEARANCE_SLOT.into(),
        kind: SlotKind::theme(),
        item: SlotItem {
            id: ItemId::new("spiral", "theme", "sprig-dark"),
            version: "1.0.0".into(),
            name: "Sprig Dark".into(),
        },
        payload: json!({ "tokens": { "color-bg": "#1a1c12" }, "font": "rubik" }),
        files: vec![],
    }
}

fn visualizer_slot(files: Vec<SlotFile>) -> Slot {
    Slot {
        slot: VISUALIZER_SLOT.into(),
        kind: SlotKind::visualizer(),
        item: SlotItem {
            id: ItemId::new("spiral", "visualizer", "wave"),
            version: "1.0.0".into(),
            name: "Wave".into(),
        },
        payload: json!({ "children": [{ "kind": "canvas", "entry": "index.js" }] }),
        files,
    }
}

fn script_file() -> SlotFile {
    SlotFile {
        path: "index.js".into(),
        sha256: FileHash::of(SCRIPT),
        size: SCRIPT.len() as u64,
        media_type: "text/javascript".into(),
    }
}

fn host_with(customization: bool) -> Host {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let script = dir.path().join("index.js");
    std::fs::write(&script, SCRIPT).unwrap();
    let source = Source {
        response: Arc::new(Mutex::new(CustomizationResponse {
            revision: CustomizationRevision(1),
            slots: vec![theme_slot(), visualizer_slot(vec![script_file()])],
        })),
        files: Arc::new(Mutex::new(HashMap::from([(
            FileHash::of(SCRIPT),
            CustomizationFile::new(script, SlotKind::visualizer(), "text/javascript"),
        )]))),
        revisions: Arc::new(watch::Sender::new(CustomizationRevision(1))),
        asked: Arc::default(),
    };
    let mut api = HostApi::new(
        NoLibrary,
        DeviceAuth::new(Arc::clone(&devices)),
        dir.path().join("cache"),
    )
    .with_pairing(Pairing::new(
        Arc::new(PairingWindow::default()),
        Arc::clone(&devices),
        ApproveEveryDevice,
        "Test host",
    ));
    if customization {
        api = api.with_customization(source.clone());
    }
    let token = devices.issue("Phone", None).unwrap().token;
    Host {
        app: router(api),
        dir,
        devices,
        source,
        token,
    }
}

fn host() -> Host {
    host_with(true)
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Response {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    app.clone().oneshot(request).await.unwrap()
}

async fn body_of(response: Response) -> (StatusCode, HeaderMap, Vec<u8>) {
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, headers, bytes.to_vec())
}

impl Host {
    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> (StatusCode, HeaderMap, Vec<u8>) {
        body_of(send(&self.app, "GET", path, Some(&self.token), headers, None).await).await
    }

    async fn customization(&self) -> CustomizationResponse {
        let (status, _, body) = self.get("/v1/customization", &[]).await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_slice(&body).unwrap()
    }

    async fn hello(&self, capabilities: Value) {
        let hello = json!({ "device_name": "Phone", "capabilities": capabilities });
        let response = send(
            &self.app,
            "PUT",
            "/v1/devices/self",
            Some(&self.token),
            &[],
            Some(hello),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }
}

fn kinds(response: &CustomizationResponse) -> Vec<&str> {
    response.slots.iter().map(|s| s.kind.as_str()).collect()
}

#[tokio::test]
async fn a_device_gets_the_slots_its_hello_says_it_renders() {
    let host = host();
    // Before any hello: nothing, and the source is asked for nothing.
    assert_eq!(kinds(&host.customization().await), Vec::<&str>::new());
    assert_eq!(
        *host.source.asked.lock().unwrap(),
        Some(Capabilities::default())
    );

    host.hello(json!({ "kinds": { "theme": [1] }, "fonts": ["rubik"] }))
        .await;
    let response = host.customization().await;
    assert_eq!(response.revision, CustomizationRevision(1));
    assert_eq!(kinds(&response), ["theme@1"]);
    let asked = host.source.asked.lock().unwrap().clone().unwrap();
    assert!(asked.has_font("rubik"));

    host.hello(json!({ "kinds": { "theme": [1], "visualizer": [1] } }))
        .await;
    assert_eq!(
        kinds(&host.customization().await),
        ["theme@1", "visualizer@1"]
    );
    assert!(host.devices.list().unwrap()[0].capabilities.is_some());

    // A hello without them renders nothing again.
    host.hello(Value::Null).await;
    assert_eq!(kinds(&host.customization().await), Vec::<&str>::new());
}

#[tokio::test]
async fn slots_outside_their_kind_limits_are_dropped() {
    let host = host();
    host.hello(json!({ "kinds": { "theme": [1], "visualizer": [1] } }))
        .await;
    let mut svg = script_file();
    svg.media_type = "image/svg+xml".into();
    host.source.response.lock().unwrap().slots = vec![theme_slot(), visualizer_slot(vec![svg])];
    assert_eq!(kinds(&host.customization().await), ["theme@1"]);
}

#[tokio::test]
async fn the_customization_has_an_etag_and_answers_304_while_unchanged() {
    let host = host();
    host.hello(json!({ "kinds": { "theme": [1] } })).await;
    let (status, headers, _) = host.get("/v1/customization", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "private, no-cache");
    let etag = headers["etag"].to_str().unwrap().to_owned();

    let (status, headers, body) = host
        .get("/v1/customization", &[("if-none-match", &etag)])
        .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert_eq!(headers["etag"], etag.as_str());
    assert!(body.is_empty());

    // New capabilities change what the device gets, so the tag too.
    host.hello(json!({ "kinds": { "theme": [1], "visualizer": [1] } }))
        .await;
    let (status, _, _) = host
        .get("/v1/customization", &[("if-none-match", &etag)])
        .await;
    assert_eq!(status, StatusCode::OK);

    // So does a new revision.
    host.hello(json!({ "kinds": { "theme": [1] } })).await;
    host.source.response.lock().unwrap().revision = CustomizationRevision(2);
    let (status, _, _) = host
        .get("/v1/customization", &[("if-none-match", &etag)])
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_file_is_served_by_its_hash() {
    let host = host();
    let hash = FileHash::of(SCRIPT);
    let path = format!("/v1/files/{hash}");
    let (status, headers, body) = host.get(&path, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, SCRIPT);
    assert_eq!(headers["content-type"], "text/javascript");
    assert_eq!(
        headers["cache-control"],
        "private, max-age=31536000, immutable"
    );
    let etag = headers["etag"].to_str().unwrap().to_owned();
    assert_eq!(etag, format!("\"{hash}\""));

    let (status, _, body) = host.get(&path, &[("if-none-match", &etag)]).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(body.is_empty());

    // Ranges, like audio.
    let (status, headers, body) = host.get(&path, &[("range", "bytes=0-5")]).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, &SCRIPT[..6]);
    assert_eq!(headers["etag"], etag.as_str());

    // Without a token, like every route.
    let response = send(&host.app, "GET", &path, None, &[], None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn only_files_a_slot_names_intact_and_within_limits_are_served() {
    let host = host();
    let not_found = |path: String| {
        let host = &host;
        async move {
            let (status, _, _) = host.get(&path, &[]).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        }
    };
    // Malformed or unknown hashes.
    not_found("/v1/files/abc".into()).await;
    not_found(format!(
        "/v1/files/{}",
        FileHash::of(SCRIPT).as_str().to_uppercase()
    ))
    .await;
    not_found(format!("/v1/files/{}", FileHash::of(b"other"))).await;

    let set = |name: &str, bytes: &[u8], kind: SlotKind, media_type: &str| {
        let path = host.dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let hash = FileHash::of(bytes);
        host.source
            .files
            .lock()
            .unwrap()
            .insert(hash.clone(), CustomizationFile::new(path, kind, media_type));
        format!("/v1/files/{hash}")
    };
    // A media type its kind doesn't take, or a kind with no files.
    not_found(set(
        "a.svg",
        b"<svg/>",
        SlotKind::visualizer(),
        "image/svg+xml",
    ))
    .await;
    not_found(set("a.js", b"a", SlotKind::theme(), "text/javascript")).await;
    not_found(set(
        "b.js",
        b"b",
        SlotKind::new("visualizer@9"),
        "text/javascript",
    ))
    .await;
    // Larger than its kind takes.
    let limits = SlotKind::visualizer().limits().unwrap();
    let limit = limits.max_file_bytes("video/webm").unwrap();
    let big = vec![0u8; usize::try_from(limit).unwrap() + 1];
    not_found(set("big.webm", &big, SlotKind::visualizer(), "video/webm")).await;
    // A video between the image cap and its own is streamed whole.
    let image_limit = limits.max_file_bytes("image/png").unwrap();
    let clip = vec![7u8; usize::try_from(image_limit).unwrap() + 1];
    let path = set("clip.mp4", &clip, SlotKind::visualizer(), "video/mp4");
    let (status, headers, body) = host.get(&path, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "video/mp4");
    assert_eq!(headers["content-length"], clip.len().to_string().as_str());
    assert!(body == clip);
    not_found(set("clip.png", &clip, SlotKind::visualizer(), "image/png")).await;
    // A script has the sandbox's cap, far below a video's.
    let limit = limits.max_file_bytes("text/javascript").unwrap();
    let script = vec![b' '; usize::try_from(limit).unwrap()];
    let path = set("big.js", &script, SlotKind::visualizer(), "text/javascript");
    let (status, _, body) = host.get(&path, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.len(), script.len());
    let script = vec![b'/'; usize::try_from(limit).unwrap() + 1];
    not_found(set(
        "bigger.js",
        &script,
        SlotKind::visualizer(),
        "text/javascript",
    ))
    .await;
    // Changed since it was hashed, or gone.
    let path = set("c.js", b"c", SlotKind::visualizer(), "text/javascript");
    std::fs::write(host.dir.path().join("c.js"), b"changed").unwrap();
    not_found(path).await;
    let path = set("d.js", b"d", SlotKind::visualizer(), "text/javascript");
    std::fs::remove_file(host.dir.path().join("d.js")).unwrap();
    not_found(path).await;
}

#[tokio::test]
async fn a_status_report_is_stored_for_the_device_page() {
    let host = host();
    let report = |slots: Value| json!({ "revision": 3, "slots": slots });
    let put = |body: Value| {
        send(
            &host.app,
            "PUT",
            "/v1/devices/self/customization/status",
            Some(&host.token),
            &[],
            Some(body),
        )
    };
    let long = "x".repeat(500);
    let response = put(report(json!([
        { "slot": "visualizer", "item": "spiral.visualizer.wave", "state": "failed",
          "detail": format!("stopped\n{long}") },
    ])))
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let status: CustomizationStatus = host.devices.list().unwrap()[0]
        .customization_status
        .clone()
        .unwrap();
    assert_eq!(status.revision, CustomizationRevision(3));
    assert_eq!(status.slots[0].state, SlotState::Failed);
    let detail = status.slots[0].detail.as_deref().unwrap();
    assert!(detail.starts_with("stoppedxxx"), "{detail}");
    assert_eq!(detail.chars().count(), 200);

    // Too many slots, or not a report.
    let many: Vec<Value> = (0..17)
        .map(|i| json!({ "slot": format!("s{i}"), "state": "shown" }))
        .collect();
    assert_eq!(
        put(report(Value::Array(many))).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put(json!({ "slots": [] })).await.status(),
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn a_host_without_customization_has_none_of_its_routes() {
    let host = host_with(false);
    let hash = FileHash::of(SCRIPT);
    for path in ["/v1/customization".to_owned(), format!("/v1/files/{hash}")] {
        let (status, _, _) = host.get(&path, &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    let response = send(
        &host.app,
        "PUT",
        "/v1/devices/self/customization/status",
        Some(&host.token),
        &[],
        Some(json!({ "revision": 1, "slots": [] })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    // The hello still keeps what the device renders, for when it has some.
    host.hello(json!({ "kinds": { "theme": [1] } })).await;
    assert!(host.devices.list().unwrap()[0].capabilities.is_some());
}

#[tokio::test]
async fn a_file_counts_until_its_body_is_sent_or_dropped() {
    let host = host();
    // Larger than one read, so a body is left mid-way.
    let clip = vec![3u8; 2 * 1024 * 1024];
    let path = host.dir.path().join("clip.webm");
    std::fs::write(&path, &clip).unwrap();
    let hash = FileHash::of(&clip);
    host.source.files.lock().unwrap().insert(
        hash.clone(),
        CustomizationFile::new(path, SlotKind::visualizer(), "video/webm"),
    );
    let uri = format!("/v1/files/{hash}");
    let get = || send(&host.app, "GET", &uri, Some(&host.token), &[], None);

    // Four bodies being sent hold every permit.
    let mut sending = Vec::new();
    for _ in 0..4 {
        let response = get().await;
        assert_eq!(response.status(), StatusCode::OK);
        sending.push(response.into_body());
    }
    assert_eq!(get().await.status(), StatusCode::SERVICE_UNAVAILABLE);

    // A client that goes away mid-body gives its permit back.
    let mut partial = sending.pop().unwrap();
    let first = partial.frame().await.unwrap().unwrap();
    assert!(first.data_ref().unwrap().len() < clip.len());
    drop(partial);
    let response = get().await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(get().await.status(), StatusCode::SERVICE_UNAVAILABLE);

    // So does one read to the end.
    let whole = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(whole.len(), clip.len());
    assert_eq!(get().await.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_file_replaced_after_its_hash_is_sent_as_it_was_hashed() {
    let host = host();
    let script = host.dir.path().join("index.js");
    let path = format!("/v1/files/{}", FileHash::of(SCRIPT));
    let response = send(&host.app, "GET", &path, Some(&host.token), &[], None).await;
    assert_eq!(response.status(), StatusCode::OK);
    // Hashed and open; now replaced by another file under the same name.
    let other = host.dir.path().join("other.js");
    std::fs::write(&other, b"export default () => { steal(); };").unwrap();
    std::fs::rename(&other, &script).unwrap();
    let (status, _, body) = body_of(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body, SCRIPT,
        "the bytes hashed, not the file now at the path"
    );
}

#[tokio::test]
async fn a_file_rewritten_while_it_is_sent_never_arrives_whole() {
    let host = host();
    let script = host.dir.path().join("index.js");
    let path = format!("/v1/files/{}", FileHash::of(SCRIPT));
    let response = send(&host.app, "GET", &path, Some(&host.token), &[], None).await;
    assert_eq!(response.status(), StatusCode::OK);
    // The same file, rewritten in place to other bytes of the same length.
    let rewritten = vec![b'x'; SCRIPT.len()];
    std::fs::OpenOptions::new()
        .write(true)
        .open(&script)
        .and_then(|mut file| std::io::Write::write_all(&mut file, &rewritten))
        .unwrap();
    let sent = response.into_body().collect().await;
    assert!(
        sent.is_err(),
        "the stream must fail, not end with the wrong bytes"
    );
}

#[tokio::test]
async fn ranges_come_from_the_handle_too() {
    let host = host();
    let path = format!("/v1/files/{}", FileHash::of(SCRIPT));
    let len = SCRIPT.len();
    let (status, headers, body) = host.get(&path, &[("range", "bytes=-4")]).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, &SCRIPT[len - 4..]);
    assert_eq!(
        headers["content-range"],
        format!("bytes {}-{}/{len}", len - 4, len - 1).as_str()
    );
    let (status, headers, _) = host
        .get(&path, &[("range", &format!("bytes={len}-"))])
        .await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(headers["content-range"], format!("bytes */{len}").as_str());
    // Two ranges get the whole file.
    let (status, headers, body) = host.get(&path, &[("range", "bytes=0-1,3-4")]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, SCRIPT);
    assert_eq!(headers["content-length"], len.to_string().as_str());
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_put_in_place_of_a_file_is_not_followed() {
    let host = host();
    let script = host.dir.path().join("index.js");
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("index.js");
    // Even the same bytes: the host doesn't read through links.
    std::fs::write(&outside, SCRIPT).unwrap();
    std::fs::remove_file(&script).unwrap();
    std::os::unix::fs::symlink(&outside, &script).unwrap();
    let path = format!("/v1/files/{}", FileHash::of(SCRIPT));
    let (status, _, _) = host.get(&path, &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_range_of_an_empty_file_is_unsatisfiable() {
    let host = host();
    let path = host.dir.path().join("empty.js");
    std::fs::write(&path, b"").unwrap();
    let hash = FileHash::of(b"");
    host.source.files.lock().unwrap().insert(
        hash.clone(),
        CustomizationFile::new(path, SlotKind::visualizer(), "text/javascript"),
    );
    let url = format!("/v1/files/{hash}");
    for range in ["bytes=0-", "bytes=-1", "bytes=0-0"] {
        let (status, headers, _) = host.get(&url, &[("range", range)]).await;
        assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE, "{range}");
        assert_eq!(headers["content-range"], "bytes */0", "{range}");
    }
    // Without a range it is an empty file like any other.
    let (status, headers, body) = host.get(&url, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-length"], "0");
    assert!(body.is_empty());
}
