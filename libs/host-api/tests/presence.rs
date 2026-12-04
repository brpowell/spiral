//! Device presence through the router: a request holds its device
//! connected until its body is gone, and unpairing drops it at once.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use spiral_host_api::{
    router, ApproveEveryDevice, DeviceAuth, DeviceStore, HostApi, HostFuture, HostLibrary,
    HostLibraryError, Pairing, PairingWindow, IDLE_WINDOW,
};
use spiral_sync::{ChangesResponse, HostState, LibraryId, Rev, Snapshot, SyncCursor};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tower::ServiceExt;

struct StateOnly;

impl HostLibrary for StateOnly {
    fn host_state(&self) -> HostFuture<'_, HostState> {
        Box::pin(async {
            Ok(HostState {
                library_id: LibraryId::new("018d0000-0000-7000-8000-00000000f1f0"),
                rev: Rev(1),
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

async fn call(app: &Router, method: &str, path: &str, token: &str) -> Response {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(request).await.unwrap()
}

/// Lets the expiry task run after the clock moved.
async fn settle() {
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
}

fn ids(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[tokio::test(start_paused = true)]
async fn a_response_body_holds_its_device_until_it_is_gone() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    let presence = host.devices.presence().clone();
    assert!(presence.connected().is_empty());

    // A body not yet read stands in for a long audio stream.
    let response = call(&host.app, "GET", "/v1/sync/state", &phone.token).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(presence.connected(), ids(&[&phone.device.id]));
    tokio::time::advance(IDLE_WINDOW * 3).await;
    settle().await;
    assert_eq!(presence.connected(), ids(&[&phone.device.id]));

    // Once the body is sent, the idle window starts.
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    tokio::time::advance(IDLE_WINDOW - Duration::from_secs(1)).await;
    settle().await;
    assert_eq!(presence.connected(), ids(&[&phone.device.id]));
    tokio::time::advance(Duration::from_secs(1)).await;
    settle().await;
    assert!(presence.connected().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_bad_token_connects_nothing() {
    let host = host();
    host.devices.issue("Phone", None).unwrap();
    let response = call(&host.app, "GET", "/v1/sync/state", "not-a-token").await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(host.devices.presence().connected().is_empty());
}

#[tokio::test(start_paused = true)]
async fn unpairing_drops_the_device_at_once() {
    let host = host();
    let phone = host.devices.issue("Phone", None).unwrap();
    let tablet = host.devices.issue("Tablet", None).unwrap();
    let presence = host.devices.presence().clone();
    let mut changes = presence.subscribe();

    // The phone has a body in flight while it unpairs on another request.
    let streaming = call(&host.app, "GET", "/v1/sync/state", &phone.token).await;
    call(&host.app, "GET", "/v1/sync/state", &tablet.token).await;
    assert_eq!(
        *changes.borrow_and_update(),
        ids(&[&phone.device.id, &tablet.device.id])
    );

    let response = call(&host.app, "DELETE", "/v1/devices/self", &phone.token).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(changes.has_changed().unwrap());
    assert_eq!(*changes.borrow_and_update(), ids(&[&tablet.device.id]));
    // The unpairing request's own hold, and the stream's, end without
    // bringing it back.
    drop(response);
    drop(streaming);
    assert_eq!(presence.connected(), ids(&[&tablet.device.id]));
}
