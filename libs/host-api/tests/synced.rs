//! A device's last sync through the router: `PUT /v1/devices/self/sync`
//! stores it, and fetching alone doesn't.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use serde_json::json;
use spiral_host_api::{
    router, ApproveEveryDevice, DeviceAuth, DeviceStore, HostApi, HostFuture, HostLibrary,
    HostLibraryError, Pairing, PairingWindow,
};
use spiral_sync::{ChangesResponse, HostState, LibraryId, Rev, Snapshot, SyncCursor};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tower::ServiceExt;

/// A library at rev 5. Answers `/sync/state`; snapshots and changes fail.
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

    fn changes<'a>(&'a self, _cursor: &'a SyncCursor) -> HostFuture<'a, ChangesResponse> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }
}

struct Host {
    _dir: TempDir,
    devices: Arc<DeviceStore>,
    app: Router,
}

fn host() -> Host {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let app = router(
        HostApi::new(
            StateOnly,
            DeviceAuth::new(Arc::clone(&devices)),
            dir.path().join("cache"),
        )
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

const LIBRARY: &str = "018d0000-0000-7000-8000-00000000f1f0";

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    body: Option<String>,
) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"));
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request
        .body(body.map_or_else(Body::empty, Body::from))
        .unwrap();
    app.clone().oneshot(request).await.unwrap()
}

async fn ack(app: &Router, token: &str, library_id: &str, rev: u64) -> Response {
    let body = json!({ "library_id": library_id, "rev": rev }).to_string();
    send(app, "PUT", "/v1/devices/self/sync", token, Some(body)).await
}

fn last_synced(devices: &DeviceStore, id: &str) -> (Option<i64>, Option<u64>) {
    let device = devices
        .list()
        .unwrap()
        .into_iter()
        .find(|device| device.id == id)
        .unwrap();
    (device.last_synced_at_ms, device.last_synced_rev)
}

#[tokio::test]
async fn an_ack_stores_when_and_which_rev() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();

    let response = ack(&host.app, &phone.token, LIBRARY, 5).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let (at, rev) = last_synced(&host.devices, &phone.device.id);
    assert!(at.unwrap() >= phone.device.created_at_ms);
    assert_eq!(rev, Some(5));

    // Behind is fine: the page can say so.
    let response = ack(&host.app, &phone.token, LIBRARY, 3).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(last_synced(&host.devices, &phone.device.id).1, Some(3));
}

#[tokio::test]
async fn fetching_alone_is_not_a_sync() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    for path in [
        "/v1/sync/state",
        "/v1/sync/snapshot",
        "/v1/sync/changes?library_id=x&since=0",
    ] {
        send(&host.app, "GET", path, &phone.token, None).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(last_synced(&host.devices, &phone.device.id), (None, None));
}

#[tokio::test]
async fn an_ack_for_another_library_or_a_future_rev_is_a_conflict() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();

    let other = ack(&host.app, &phone.token, "another-library", 5).await;
    assert_eq!(other.status(), StatusCode::CONFLICT);
    let ahead = ack(&host.app, &phone.token, LIBRARY, 6).await;
    assert_eq!(ahead.status(), StatusCode::CONFLICT);
    let not_a_cursor = send(
        &host.app,
        "PUT",
        "/v1/devices/self/sync",
        &phone.token,
        Some(json!({ "rev": "five" }).to_string()),
    )
    .await;
    assert_eq!(not_a_cursor.status(), StatusCode::BAD_REQUEST);
    assert_eq!(last_synced(&host.devices, &phone.device.id), (None, None));
}

#[tokio::test]
async fn an_ack_needs_a_paired_device() {
    let host = host();
    let response = ack(&host.app, "not-a-token", LIBRARY, 5).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn reporting_downloads_refreshes_the_last_sync() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    let id = &phone.device.id;
    let long_ago = phone.device.created_at_ms - 600_000;
    assert!(host.devices.synced(id, 5, long_ago).unwrap());

    let report = json!({ "type": "inventory", "held": [] }).to_string();
    let path = "/v1/devices/self/downloads";
    let response = send(&host.app, "PUT", path, &phone.token, Some(report)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let (at, rev) = last_synced(&host.devices, id);
    assert!(at.unwrap() >= phone.device.created_at_ms);
    assert_eq!(rev, Some(5));
}
