//! Pairing races: the host closes or reopens the window after the user
//! approved a device but before it was stored, or the request times out
//! meanwhile. The wait's handler awaits `host_state()` in that gap. A device is
//! stored only by a pairing that answers 200: a refused (403) or timed-out
//! one leaves no row, so the host never lists a device that can't connect.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use serde_json::json;
use spiral_host_api::{
    router, ApproveEveryDevice, CloseReason, DeviceAuth, DeviceStore, HostApi, HostFuture,
    HostLibrary, HostLibraryError, HostLimits, Pairing, PairingConfig, PairingWindow, WindowStatus,
};
use spiral_sync::{
    ChangesResponse, HostState, LibraryId, PairResponse, PairingSecret, Rev, Snapshot, SyncCursor,
};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::Notify;
use tower::ServiceExt;

/// `host_state` says when it is reached and waits for the test to let it go.
struct Gated {
    reached: Arc<Notify>,
    release: Arc<Notify>,
}

impl HostLibrary for Gated {
    fn host_state(&self) -> HostFuture<'_, HostState> {
        Box::pin(async move {
            self.reached.notify_one();
            self.release.notified().await;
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
    fn changes<'a>(&'a self, _: &'a SyncCursor) -> HostFuture<'a, ChangesResponse> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }
}

struct Fx {
    app: Router,
    window: Arc<PairingWindow>,
    devices: Arc<DeviceStore>,
    reached: Arc<Notify>,
    release: Arc<Notify>,
    _dir: TempDir,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let window = Arc::new(PairingWindow::new(PairingConfig::default()));
    let reached = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let app = router(
        HostApi::new(
            Gated {
                reached: Arc::clone(&reached),
                release: Arc::clone(&release),
            },
            DeviceAuth::new(Arc::clone(&devices)),
            std::env::temp_dir().join("spiral-host-api-unused-cache"),
        )
        .with_pairing(Pairing::new(
            Arc::clone(&window),
            Arc::clone(&devices),
            // The user approved this device: the question is what a close
            // or reopen after that approval does.
            ApproveEveryDevice,
            "host",
        )),
    );
    Fx {
        app,
        window,
        devices,
        reached,
        release,
        _dir: dir,
    }
}

fn post(path: &str, body: serde_json::Value) -> Request<Body> {
    Request::post(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// Claims with `secret` and, once claimed, waits for the answer: the claim's
/// response if it was refused, else the wait's.
async fn pair(app: Router, secret: PairingSecret) -> Result<Response, Infallible> {
    let claim = post(
        "/v1/pair",
        json!({ "secret": secret, "device_name": "Phone", "nonce": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA" }),
    );
    let claimed = app.clone().oneshot(claim).await?;
    if claimed.status() != StatusCode::ACCEPTED {
        return Ok(claimed);
    }
    let claimed: serde_json::Value =
        serde_json::from_slice(&to_bytes(claimed.into_body(), 1 << 16).await.unwrap()).unwrap();
    app.oneshot(post(
        "/v1/pair/wait",
        json!({ "secret": secret, "attempt": claimed["attempt"] }),
    ))
    .await
}

fn reason(window: &PairingWindow) -> Option<CloseReason> {
    window.subscribe().borrow().close_reason
}

/// The host closes the window (dialog closed, host stopping: `drain` calls
/// `window.close()` first) after the approval but before the device is
/// stored: the device is refused and nothing is stored.
#[tokio::test]
async fn a_close_after_approval_refuses_the_device() {
    let fx = fx();
    let opened = fx.window.open().unwrap();
    let request = tokio::spawn(pair(fx.app.clone(), opened.secret.clone()));
    tokio::time::timeout(Duration::from_secs(5), fx.reached.notified())
        .await
        .expect("the handler reached host_state after the approval");
    assert_eq!(fx.window.status(), WindowStatus::Confirming);

    fx.window.close();
    assert_eq!(fx.window.status(), WindowStatus::Closed);

    fx.release.notify_one();
    let response = request.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = to_bytes(response.into_body(), 1 << 16).await.unwrap();
    assert!(serde_json::from_slice::<PairResponse>(&body).is_err());
    let refused: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(refused["reason"], "window_closed");
    assert!(fx.devices.list().unwrap().is_empty());
    assert_eq!(reason(&fx.window), Some(CloseReason::Closed));
}

/// Same gap, but the host reopens the window (Add device's "New code"):
/// the old device is refused, and the new window stays open.
#[tokio::test]
async fn a_reopen_after_approval_refuses_the_device() {
    let fx = fx();
    let first = fx.window.open().unwrap();
    let request = tokio::spawn(pair(fx.app.clone(), first.secret.clone()));
    tokio::time::timeout(Duration::from_secs(5), fx.reached.notified())
        .await
        .unwrap();
    let second = fx.window.open().unwrap();
    assert_ne!(first.generation, second.generation);

    fx.release.notify_one();
    let response = request.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(fx.devices.list().unwrap().is_empty());
    assert!(matches!(fx.window.status(), WindowStatus::Open { .. }));
    assert_eq!(reason(&fx.window), None);
}

/// No close or reopen: the device pairs and the window closes as paired.
#[tokio::test]
async fn an_undisturbed_approval_pairs() {
    let fx = fx();
    let opened = fx.window.open().unwrap();
    let request = tokio::spawn(pair(fx.app.clone(), opened.secret.clone()));
    tokio::time::timeout(Duration::from_secs(5), fx.reached.notified())
        .await
        .unwrap();
    fx.release.notify_one();
    let response = request.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1 << 16).await.unwrap();
    let paired: PairResponse = serde_json::from_slice(&body).unwrap();
    assert!(!paired.token.is_empty());
    assert_eq!(fx.devices.list().unwrap().len(), 1);
    assert_eq!(reason(&fx.window), Some(CloseReason::Paired));
}

/// The handler dropped in the gap (client left, response timeout, host
/// drain past its deadline): the window closes as Failed and nothing is
/// stored, because `host_state` is a plain await.
#[tokio::test]
async fn a_handler_dropped_after_approval_closes_the_window_as_failed() {
    let fx = fx();
    let opened = fx.window.open().unwrap();
    let request = tokio::spawn(pair(fx.app.clone(), opened.secret.clone()));
    tokio::time::timeout(Duration::from_secs(5), fx.reached.notified())
        .await
        .unwrap();
    request.abort();
    let _ = request.await;
    assert_eq!(fx.window.status(), WindowStatus::Closed);
    assert_eq!(reason(&fx.window), Some(CloseReason::Failed));
    assert!(fx.devices.list().unwrap().is_empty());
}

/// Control: a close before the user answers refuses the device (403).
#[tokio::test]
async fn a_close_before_the_answer_refuses() {
    use spiral_host_api::{ConfirmFuture, PairingConfirm};
    struct Slow(Arc<Notify>, Arc<Notify>);
    impl PairingConfirm for Slow {
        fn confirm<'a>(&'a self, _: &'a str, _: &'a str) -> ConfirmFuture<'a> {
            Box::pin(async move {
                self.0.notify_one();
                self.1.notified().await;
                true
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let window = Arc::new(PairingWindow::new(PairingConfig::default()));
    let asked = Arc::new(Notify::new());
    let answer = Arc::new(Notify::new());
    let lib_reached = Arc::new(Notify::new());
    let lib_release = Arc::new(Notify::new());
    lib_release.notify_one();
    let app = router(
        HostApi::new(
            Gated {
                reached: lib_reached,
                release: lib_release,
            },
            DeviceAuth::new(Arc::clone(&devices)),
            std::env::temp_dir().join("spiral-host-api-unused-cache"),
        )
        .with_pairing(Pairing::new(
            Arc::clone(&window),
            Arc::clone(&devices),
            Slow(Arc::clone(&asked), Arc::clone(&answer)),
            "host",
        )),
    );
    let opened = window.open().unwrap();
    let request = tokio::spawn(pair(app, opened.secret.clone()));
    tokio::time::timeout(Duration::from_secs(5), asked.notified())
        .await
        .unwrap();
    window.close();
    answer.notify_one();
    let response = request.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(devices.list().unwrap().is_empty());
}

/// The request times out while the approved device is being stored (here:
/// while the library is slow to answer `host_state`). The route's timeout
/// drops the handler; the window closes as failed and no device is left
/// for the host to list as "Never seen".
#[tokio::test]
async fn a_pairing_that_times_out_while_stored_stores_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let window = Arc::new(PairingWindow::new(PairingConfig {
        confirm_timeout: Duration::from_millis(50),
        ..PairingConfig::default()
    }));
    let reached = Arc::new(Notify::new());
    // Never released: the library hangs until the request times out.
    let release = Arc::new(Notify::new());
    let app = router(
        HostApi::new(
            Gated {
                reached: Arc::clone(&reached),
                release,
            },
            DeviceAuth::new(Arc::clone(&devices)),
            std::env::temp_dir().join("spiral-host-api-unused-cache"),
        )
        .with_limits(HostLimits {
            response_timeout: Duration::from_millis(100),
            ..HostLimits::default()
        })
        .with_pairing(Pairing::new(
            Arc::clone(&window),
            Arc::clone(&devices),
            ApproveEveryDevice,
            "host",
        )),
    );
    let opened = window.open().unwrap();
    let response = pair(app, opened.secret.clone()).await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    tokio::time::timeout(Duration::from_secs(1), reached.notified())
        .await
        .expect("the approval got as far as storing");
    assert!(devices.list().unwrap().is_empty());
    assert_eq!(reason(&window), Some(CloseReason::Failed));
}

/// Closes racing pairings at every point: whatever the timing, a device is
/// stored exactly when its pairing answers 200 and the window closes as
/// paired.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_at_any_moment_never_leaves_a_device_behind() {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let window = Arc::new(PairingWindow::new(PairingConfig::default()));
    let app = router(
        HostApi::new(
            Ready,
            DeviceAuth::new(Arc::clone(&devices)),
            std::env::temp_dir().join("spiral-host-api-unused-cache"),
        )
        .with_pairing(Pairing::new(
            Arc::clone(&window),
            Arc::clone(&devices),
            ApproveEveryDevice,
            "host",
        )),
    );
    let mut paired = 0;
    for round in 0..200u64 {
        let opened = window.open().unwrap();
        let request = tokio::spawn(pair(app.clone(), opened.secret.clone()));
        let closer = {
            let window = Arc::clone(&window);
            tokio::spawn(async move {
                for _ in 0..(round % 20) {
                    tokio::task::yield_now().await;
                }
                window.close_if(opened.generation);
            })
        };
        let status = request.await.unwrap().unwrap().status();
        closer.await.unwrap();
        let rows = devices.list().unwrap().len();
        match status {
            StatusCode::OK => {
                paired += 1;
                assert_eq!(reason(&window), Some(CloseReason::Paired));
            }
            StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => {
                assert_ne!(reason(&window), Some(CloseReason::Paired));
            }
            other => panic!("unexpected {other}"),
        }
        assert_eq!(rows, paired, "round {round}: {status}");
    }
}

/// The request goes away (a disconnect, the response timeout) the moment
/// the device is stored: the window says paired. By then the handler must
/// be past its last await, so it still answers 200. A handler that could be
/// dropped there would leave a device that never got its token, listed as
/// "Never seen".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_dropped_as_the_device_is_stored_still_answers() {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let window = Arc::new(PairingWindow::new(PairingConfig::default()));
    let app = router(
        HostApi::new(
            Ready,
            DeviceAuth::new(Arc::clone(&devices)),
            std::env::temp_dir().join("spiral-host-api-unused-cache"),
        )
        .with_pairing(Pairing::new(
            Arc::clone(&window),
            Arc::clone(&devices),
            ApproveEveryDevice,
            "host",
        )),
    );
    for round in 1..=20 {
        let opened = window.open().unwrap();
        let mut changes = window.subscribe();
        let request = tokio::spawn(pair(app.clone(), opened.secret.clone()));
        let abort = request.abort_handle();
        let dropper = tokio::spawn(async move {
            let _ = changes
                .wait_for(|state| state.close_reason == Some(CloseReason::Paired))
                .await;
            abort.abort();
        });
        let response = request
            .await
            .unwrap_or_else(|e| panic!("round {round}: dropped after storing: {e}"));
        assert_eq!(response.unwrap().status(), StatusCode::OK);
        dropper.await.unwrap();
        assert_eq!(devices.list().unwrap().len(), round);
    }
}

/// A library that answers at once.
struct Ready;

impl HostLibrary for Ready {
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
    fn changes<'a>(&'a self, _: &'a SyncCursor) -> HostFuture<'a, ChangesResponse> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }
}
