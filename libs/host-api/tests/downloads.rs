//! Offline downloads through the router: the hello's download fields, the
//! plan (`GET`/`PATCH /v1/devices/self/downloads/plan`) and the held set
//! (`PUT /v1/devices/self/downloads`), with their auth and body limits.

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use spiral_host_api::{
    router, ApproveEveryDevice, DevTokenAuth, DeviceAuth, DeviceStore, HostApi, HostFuture,
    HostLibrary, HostLibraryError, HostLimits, Pairing, PairingWindow,
};
use spiral_sync::{
    ChangesResponse, DownloadPlan, HeldSet, HeldTrack, HostState, LibraryId, Rev, Snapshot,
    SyncCursor,
};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use tempfile::TempDir;
use tower::ServiceExt;

struct StateOnly;

impl HostLibrary for StateOnly {
    fn host_state(&self) -> HostFuture<'_, HostState> {
        Box::pin(async {
            Ok(HostState {
                library_id: LibraryId::new("018d0000-0000-7000-8000-00000000f1f0"),
                rev: Rev(5),
                oldest_rev: Rev(0),
            })
        })
    }

    fn snapshot(&self) -> HostFuture<'_, Snapshot> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }

    fn track_file<'a>(&'a self, _track_id: &'a str) -> HostFuture<'a, Option<PathBuf>> {
        // Any file does.
        Box::pin(async {
            Ok(Some(
                concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").into(),
            ))
        })
    }

    fn changes<'a>(&'a self, _cursor: &'a SyncCursor) -> HostFuture<'a, ChangesResponse> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }
}

struct Host {
    _dir: TempDir,
    devices: Arc<DeviceStore>,
    app: Router,
}

fn host_with(limits: HostLimits) -> Host {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let app = router(
        HostApi::new(
            StateOnly,
            DeviceAuth::new(Arc::clone(&devices)),
            dir.path().join("cache"),
        )
        .with_limits(limits)
        .with_pairing(Pairing::new(
            Arc::new(PairingWindow::default()),
            Arc::clone(&devices),
            ApproveEveryDevice,
            "Test host",
        )),
    );
    Host {
        _dir: dir,
        devices,
        app,
    }
}

fn host() -> Host {
    host_with(HostLimits::default())
}

const PLAN: &str = "/v1/devices/self/downloads/plan";
const HELD: &str = "/v1/devices/self/downloads";

fn request(method: &str, path: &str, token: Option<&str>) -> axum::http::request::Builder {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    request
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> Response {
    let mut builder = request(method, path, Some(token));
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    app.clone().oneshot(request).await.unwrap()
}

async fn json_of(response: Response) -> (StatusCode, HeaderMap, Value) {
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, headers, value)
}

fn held(tracks: &[(&str, &str)]) -> HeldSet {
    tracks
        .iter()
        .map(|(id, v)| HeldTrack {
            track_id: (*id).into(),
            audio_version: (*v).into(),
        })
        .collect()
}

fn inventory(tracks: &[(&str, &str)]) -> Value {
    json!({
        "type": "inventory",
        "held": tracks
            .iter()
            .map(|(id, v)| json!({ "track_id": id, "audio_version": v }))
            .collect::<Vec<_>>(),
    })
}

#[tokio::test]
async fn the_hello_stores_the_download_fields() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    let hello = json!({ "device_name": "Phone", "supports_downloads": true, "free_bytes": 1234, "total_bytes": 5678,
        "shape": { "kind": "phone", "screen": [1206, 2622], "front": "pill" } });
    let response = send(
        &host.app,
        "PUT",
        "/v1/devices/self",
        &phone.token,
        Some(hello),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let device = &host.devices.list().unwrap()[0];
    assert!(device.supports_downloads);
    assert_eq!(device.free_bytes, Some(1234));
    assert_eq!(device.total_bytes, Some(5678));
    assert_eq!(device.shape.as_ref().unwrap().screen, [1206, 2622]);

    // An older client leaves them out.
    let hello = json!({ "device_name": "Phone" });
    send(
        &host.app,
        "PUT",
        "/v1/devices/self",
        &phone.token,
        Some(hello),
    )
    .await;
    let device = &host.devices.list().unwrap()[0];
    assert!(!device.supports_downloads);
    assert_eq!(device.free_bytes, None);
    assert_eq!(device.total_bytes, None);
    assert_eq!(device.shape, None);
}

#[tokio::test]
async fn the_plan_has_an_etag_and_answers_304_while_unchanged() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    let (status, headers, body) =
        json_of(send(&host.app, "GET", PLAN, &phone.token, None).await).await;
    assert_eq!(status, StatusCode::OK);
    let plan: DownloadPlan = serde_json::from_value(body).unwrap();
    assert_eq!(plan, DownloadPlan::default());
    let etag = headers.get("etag").unwrap().to_str().unwrap().to_owned();

    let revalidate = |etag: String| {
        let app = host.app.clone();
        let token = phone.token.clone();
        async move {
            let request = request("GET", PLAN, Some(&token))
                .header("if-none-match", etag)
                .body(Body::empty())
                .unwrap();
            app.oneshot(request).await.unwrap()
        }
    };
    let response = revalidate(etag.clone()).await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(response.headers().get("etag").unwrap(), etag.as_str());
    assert_eq!(
        revalidate(format!("W/{etag}")).await.status(),
        StatusCode::NOT_MODIFIED
    );

    // The host's page pins a track: the tag moves, and the old one gets 200.
    host.devices
        .edit_download_plan_as_host(
            &phone.device.id,
            &[spiral_sync::PlanEdit::Pin {
                track_ids: vec!["t1".into()],
                at_ms: 0,
            }],
        )
        .unwrap();
    let (status, headers, body) = json_of(revalidate(etag.clone()).await).await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(headers.get("etag").unwrap(), etag.as_str());
    let plan: DownloadPlan = serde_json::from_value(body).unwrap();
    assert!(plan.wants("t1"));
}

#[tokio::test]
async fn a_patch_answers_the_whole_plan_with_future_times_clamped() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    let before = now_ms();
    let patch = json!({ "edits": [
        { "op": "switch_on", "clear_exclusions": false, "at_ms": i64::MAX },
        { "op": "exclude", "track_ids": ["t1"], "at_ms": 1 },
    ] });
    let (status, headers, body) =
        json_of(send(&host.app, "PATCH", PLAN, &phone.token, Some(patch)).await).await;
    let after = now_ms();
    assert_eq!(status, StatusCode::OK);
    let plan: DownloadPlan = serde_json::from_value(body).unwrap();
    assert!(plan.auto);
    assert!(
        (before..=after).contains(&plan.auto_at_ms),
        "{}",
        plan.auto_at_ms
    );
    assert!(!plan.wants("t1"));
    assert_eq!(
        plan,
        host.devices
            .download_plan(&phone.device.id)
            .unwrap()
            .unwrap()
    );
    // The answer's tag is the one a GET gives.
    let (_, get_headers, _) = json_of(send(&host.app, "GET", PLAN, &phone.token, None).await).await;
    assert_eq!(headers.get("etag"), get_headers.get("etag"));

    // The device's clock can't outrun the host's: the host page's switch,
    // made after, wins.
    host.devices
        .edit_download_plan_as_host(
            &phone.device.id,
            &[spiral_sync::PlanEdit::SwitchOff {
                downloaded: spiral_sync::SwitchOffChoice::RemoveAll,
                at_ms: 0,
            }],
        )
        .unwrap();
    assert!(
        !host
            .devices
            .download_plan(&phone.device.id)
            .unwrap()
            .unwrap()
            .auto
    );
}

#[tokio::test]
async fn switching_off_with_keep_pins_what_the_device_reported() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    let on = json!({ "edits": [{ "op": "switch_on", "clear_exclusions": false, "at_ms": 1 }] });
    send(&host.app, "PATCH", PLAN, &phone.token, Some(on)).await;
    let report = inventory(&[("a", "1"), ("b", "1")]);
    send(&host.app, "PUT", HELD, &phone.token, Some(report)).await;

    let off = json!({ "edits": [{ "op": "switch_off", "downloaded": "keep", "at_ms": 2 }] });
    let (status, _, body) =
        json_of(send(&host.app, "PATCH", PLAN, &phone.token, Some(off)).await).await;
    assert_eq!(status, StatusCode::OK);
    let plan: DownloadPlan = serde_json::from_value(body).unwrap();
    assert!(!plan.auto);
    assert!(plan.wants("a") && plan.wants("b") && !plan.wants("c"));
}

#[tokio::test]
async fn held_reports_check_the_hash() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    let id = &phone.device.id;
    let report = |body: Value| send(&host.app, "PUT", HELD, &phone.token, Some(body));

    let (status, _, body) = json_of(report(inventory(&[("a", "1"), ("b", "1")])).await).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "status": "ok" }));

    let delta = json!({
        "type": "delta",
        "added": [{ "track_id": "c", "audio_version": "1" }],
        "removed": ["a"],
        "hash": held(&[("b", "1"), ("c", "1")]).hash(),
    });
    let (_, _, body) = json_of(report(delta).await).await;
    assert_eq!(body, json!({ "status": "ok" }));
    assert_eq!(
        host.devices.held_set(id).unwrap(),
        Some(held(&[("b", "1"), ("c", "1")]))
    );

    // A delta from a device that missed a step: the hashes differ.
    let delta = json!({
        "type": "delta",
        "added": [{ "track_id": "d", "audio_version": "1" }],
        "removed": [],
        "hash": held(&[("a", "1"), ("b", "1"), ("c", "1"), ("d", "1")]).hash(),
    });
    let (status, _, body) = json_of(report(delta).await).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "status": "inventory_needed" }));
    assert_eq!(
        host.devices.held_set(id).unwrap(),
        Some(held(&[("b", "1"), ("c", "1")])),
        "the stored set is unchanged"
    );

    let (status, _, _) = json_of(report(json!({ "type": "nonsense" })).await).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_download_routes_need_a_paired_device() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    host.devices.revoke(&phone.device.id).unwrap();
    for (method, path, body) in [
        ("GET", PLAN, None),
        ("PATCH", PLAN, Some(json!({ "edits": [] }))),
        ("PUT", HELD, Some(inventory(&[]))),
    ] {
        for token in ["not-a-token", phone.token.as_str()] {
            let response = send(&host.app, method, path, token, body.clone()).await;
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path}"
            );
        }
    }
}

#[tokio::test]
async fn a_host_without_pairing_answers_404() {
    let dir = tempfile::tempdir().unwrap();
    let app = router(HostApi::new(
        StateOnly,
        DevTokenAuth::new("dev-token"),
        dir.path().join("cache"),
    ));
    for (method, path, body) in [
        ("GET", PLAN, None),
        ("PATCH", PLAN, Some(json!({ "edits": [] }))),
        ("PUT", HELD, Some(inventory(&[]))),
    ] {
        let response = send(&app, method, path, "dev-token", body).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method} {path}");
    }
}

/// An inventory body of `tracks` tracks, about 75 bytes each.
fn big_inventory(tracks: usize) -> String {
    let held: Vec<_> = (0..tracks)
        .map(|i| (format!("018d0000-0000-7000-8000-{i:012}"), "1".to_owned()))
        .collect();
    let refs: Vec<(&str, &str)> = held.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    inventory(&refs).to_string()
}

fn put_bytes(path: &str, token: Option<&str>, body: String, declare: bool) -> Request<Body> {
    let mut builder = request("PUT", path, token).header("content-type", "application/json");
    if declare {
        builder = builder.header("content-length", body.len());
    }
    builder.body(Body::from(body)).unwrap()
}

#[tokio::test]
async fn a_large_library_inventory_fits() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    // 100,000 tracks: about 7 MB, far past the 4 KiB every other route takes.
    let body = big_inventory(100_000);
    assert!(body.len() > 6_000_000, "{}", body.len());
    let response = host
        .app
        .clone()
        .oneshot(put_bytes(HELD, Some(&phone.token), body, true))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        host.devices
            .held_set(&phone.device.id)
            .unwrap()
            .unwrap()
            .len(),
        100_000
    );
}

#[tokio::test]
async fn the_download_routes_have_their_own_body_limit() {
    let host = host_with(HostLimits {
        max_body_bytes: 1024,
        max_downloads_body_bytes: 16 * 1024,
        ..HostLimits::default()
    });
    let phone = host.devices.issue("Phone", None).unwrap();
    let token = Some(phone.token.as_str());
    let send = |request| host.app.clone().oneshot(request);

    // Past the router's limit, within the routes' own.
    let body = big_inventory(100);
    assert!((1024..16 * 1024).contains(&body.len()));
    for declare in [true, false] {
        let response = send(put_bytes(HELD, token, body.clone(), declare))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "declared: {declare}");
    }
    let patch = json!({ "edits": [{
        "op": "pin",
        "track_ids": (0..100).map(|i| format!("018d0000-0000-7000-8000-{i:012}")).collect::<Vec<_>>(),
        "at_ms": 1,
    }] })
    .to_string();
    assert!(patch.len() > 1024);
    let request = request("PATCH", PLAN, token)
        .header("content-type", "application/json")
        .body(Body::from(patch))
        .unwrap();
    assert_eq!(send(request).await.unwrap().status(), StatusCode::OK);

    // Past the routes' own limit: 413, declared or not.
    let body = big_inventory(300);
    assert!(body.len() > 16 * 1024);
    for declare in [true, false] {
        let (status, _, error) = json_of(
            send(put_bytes(HELD, token, body.clone(), declare))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "declared: {declare}");
        assert_eq!(error, json!({ "error": "request body too large" }));
    }

    // Every other route keeps the router's limit. (Undeclared, the hello's
    // extractor stops at it too, but answers 400.)
    let hello = json!({ "device_name": "x".repeat(2000) }).to_string();
    let response = send(put_bytes("/v1/devices/self", token, hello.clone(), true))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let response = send(put_bytes("/v1/devices/self", token, hello, false))
        .await
        .unwrap();
    assert!(response.status().is_client_error());
    assert_eq!(host.devices.list().unwrap()[0].name, "Phone");
}

/// A request body that notes whether anyone read it.
struct WatchedBody {
    read: Arc<AtomicBool>,
    data: Option<Bytes>,
}

impl http_body::Body for WatchedBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, Self::Error>>> {
        self.read.store(true, Ordering::SeqCst);
        Poll::Ready(self.data.take().map(|d| Ok(http_body::Frame::data(d))))
    }
}

#[tokio::test]
async fn an_unauthenticated_large_body_is_never_read() {
    let host = host();
    let body = big_inventory(1_000);
    for token in [None, Some("not-a-token")] {
        for (method, path) in [("PUT", HELD), ("PATCH", PLAN)] {
            let read = Arc::new(AtomicBool::new(false));
            let request = request(method, path, token)
                .header("content-type", "application/json")
                .header("content-length", body.len())
                .body(Body::new(WatchedBody {
                    read: Arc::clone(&read),
                    data: Some(Bytes::from(body.clone())),
                }))
                .unwrap();
            let response = host.app.clone().oneshot(request).await.unwrap();
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path}"
            );
            assert!(
                !read.load(Ordering::SeqCst),
                "{method} {path}: the body was read"
            );
        }
    }
    // Past even the routes' limit, it is 413 before auth, like any route.
    let request = request("PUT", HELD, None)
        .header("content-length", 17 * 1024 * 1024)
        .body(Body::empty())
        .unwrap();
    let response = host.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn download_bodies_have_their_own_count_limit() {
    let host = host_with(HostLimits {
        max_downloads_requests: 0,
        ..HostLimits::default()
    });
    let phone = host.devices.issue("Phone", None).unwrap();
    for (method, path, body) in [
        ("PATCH", PLAN, json!({ "edits": [] })),
        ("PUT", HELD, inventory(&[])),
    ] {
        let response = send(&host.app, method, path, &phone.token, Some(body)).await;
        assert_eq!(
            response.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "{method} {path}"
        );
        assert!(response.headers().contains_key("retry-after"));
    }
    // Reading the plan takes no body and no permit.
    let response = send(&host.app, "GET", PLAN, &phone.token, None).await;
    assert_eq!(response.status(), StatusCode::OK);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[tokio::test]
async fn a_whole_file_counts_as_downloading_until_the_device_reports() {
    let host = host();
    let issued = host.devices.issue("iPhone", None).unwrap();
    let (id, token) = (issued.device.id.as_str(), issued.token.as_str());
    let audio = |range: Option<&str>| {
        let mut get = request("GET", "/v1/tracks/t1/audio", Some(token));
        if let Some(range) = range {
            get = get.header("range", range);
        }
        host.app.clone().oneshot(get.body(Body::empty()).unwrap())
    };
    let downloading = || host.devices.transfers().downloading();

    // Playing a track asks for parts of it.
    let part = audio(Some("bytes=0-1")).await.unwrap();
    assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
    assert!(downloading().is_empty());

    let whole = audio(None).await.unwrap();
    assert_eq!(whole.status(), StatusCode::OK);
    assert_eq!(downloading()[id], ["t1"]);
    whole.into_body().collect().await.unwrap();
    assert_eq!(downloading()[id], ["t1"], "sent, but not confirmed");

    let response = send(&host.app, "PUT", HELD, token, Some(inventory(&[]))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(downloading().is_empty());
}
