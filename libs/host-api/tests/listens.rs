//! The listening history through the router (`GET` and `POST /v1/listens`),
//! over a real `Library.db`.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use rusqlite::Connection;
use serde_json::{json, Value};
use spiral_host_api::{
    router, ApproveEveryDevice, DeviceAuth, DeviceStore, HostApi, HostLibraryError, ListenLog,
    Pairing, PairingWindow, SqliteHostLibrary,
};
use spiral_sync::host_listens::{merge_listens, ListeningDevice, Merged};
use spiral_sync::{DeviceInstallId, ListenUpload, MAX_UPLOAD_LISTENS};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tempfile::TempDir;
use tower::ServiceExt;

const LIBRARY: &str = "018d0000-0000-7000-8000-00000000f1f0";
const TRACK: &str = "018d0000-0000-7000-8000-00000000000a";

struct Log {
    db: PathBuf,
    recording: Arc<AtomicBool>,
}

impl ListenLog for Log {
    fn recording(&self) -> bool {
        self.recording.load(Ordering::Relaxed)
    }

    fn merge(
        &self,
        device: &ListeningDevice,
        upload: &ListenUpload,
    ) -> Result<Merged, HostLibraryError> {
        let conn = Connection::open(&self.db).map_err(HostLibraryError::storage)?;
        merge_listens(&conn, device, upload, 1_784_505_600_000).map_err(HostLibraryError::storage)
    }
}

struct Host {
    dir: TempDir,
    devices: Arc<DeviceStore>,
    recording: Arc<AtomicBool>,
    app: Router,
}

async fn host(shares_history: bool) -> Host {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("Library.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(include_str!("../../sync/tests/fixtures/host_schema.sql"))
        .unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO sources (id, name, root_path, created_at) VALUES (1, 'M', '/m', 'now');
         INSERT INTO tracks (id, title, source_id, rel_path, date_added)
            VALUES ('{TRACK}', 'A', 1, 'a.mp3', 'now');"
    ))
    .unwrap();
    let recording = Arc::new(AtomicBool::new(true));
    let mut library = SqliteHostLibrary::open(&db, dir.path()).await.unwrap();
    if shares_history {
        library = library.with_listen_log(Log {
            db,
            recording: Arc::clone(&recording),
        });
    }
    let devices = Arc::new(DeviceStore::open(&dir.path().join("host")).unwrap());
    let app = router(
        HostApi::new(
            library,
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
        dir,
        devices,
        recording,
        app,
    }
}

impl Host {
    fn pair(&self, name: &str, install: &str) -> spiral_host_api::IssuedDevice {
        let install: DeviceInstallId = serde_json::from_value(json!(install)).unwrap();
        self.devices.issue(name, Some(&install)).unwrap()
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: Option<&Value>,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    async fn upload(&self, token: &str, body: &Value) -> (StatusCode, Value) {
        self.send("POST", "/v1/listens", token, Some(body)).await
    }

    async fn all(&self, token: &str) -> Value {
        let (status, page) = self.send("GET", "/v1/listens", token, None).await;
        assert_eq!(status, StatusCode::OK);
        page
    }
}

fn listen(n: u32) -> Value {
    json!({
        "id": format!("018d0000-0000-7000-9000-{n:012x}"),
        "track_id": TRACK,
        "started_at": "2026-07-13T12:00:00.000Z",
        "ended_at": "2026-07-13T12:03:00.000Z",
        "listened_seconds": 180.0,
        "track_duration_seconds": 180.0,
        "completion": "natural_end",
    })
}

fn upload(listens: Vec<Value>) -> Value {
    json!({ "library_id": LIBRARY, "listens": listens })
}

#[tokio::test]
async fn plays_from_two_phones_reach_both() {
    let host = host(true).await;
    let a = host.pair("iPhone", "install-a").token;
    let b = host.pair("iPad", "install-b").token;
    let (status, answer) = host.upload(&a, &upload(vec![listen(1)])).await;
    assert_eq!(
        (status, answer),
        (StatusCode::OK, json!({"recording": true}))
    );
    host.upload(&b, &upload(vec![listen(2)])).await;
    // The answer was lost; the phone sends it again.
    host.upload(&a, &upload(vec![listen(1)])).await;

    let page = host.all(&a).await;
    assert_eq!(page, host.all(&b).await);
    assert_eq!(page["listens"].as_array().unwrap().len(), 2);
    assert_ne!(
        page["listens"][0]["device_id"],
        page["listens"][1]["device_id"]
    );
    // What recognises a device stays on the host.
    assert!(!page.to_string().contains("install-"));

    let epoch = page["epoch"].as_str().unwrap();
    let path = format!("/v1/listens?epoch={epoch}&after={}", page["seq"]);
    let (_, next) = host.send("GET", &path, &a, None).await;
    assert_eq!(next["reset"], false);
    assert_eq!(next["listens"], json!([]));
}

#[tokio::test]
async fn a_phone_that_pairs_again_is_the_same_device() {
    let host = host(true).await;
    let first = host.pair("iPhone", "install-a");
    host.upload(&first.token, &upload(vec![listen(1)])).await;
    host.devices.revoke(&first.device.id).unwrap();
    let again = host.pair("iPhone", "install-a");
    assert_ne!(again.device.id, first.device.id);
    host.upload(&again.token, &upload(vec![listen(2)])).await;
    let page = host.all(&again.token).await;
    assert_eq!(page["devices"].as_array().unwrap().len(), 1);
    assert_eq!(
        page["listens"][0]["device_id"],
        page["listens"][1]["device_id"]
    );
}

#[tokio::test]
async fn with_history_off_plays_are_taken_and_dropped() {
    let host = host(true).await;
    let token = host.pair("iPhone", "install-a").token;
    host.recording.store(false, Ordering::Relaxed);
    let (status, answer) = host.upload(&token, &upload(vec![listen(1)])).await;
    assert_eq!(
        (status, answer),
        (StatusCode::OK, json!({"recording": false}))
    );
    let page = host.all(&token).await;
    assert_eq!(page["recording"], false);
    assert_eq!(page["listens"], json!([]));
}

#[tokio::test]
async fn bad_uploads_are_refused() {
    let host = host(true).await;
    let token = host.pair("iPhone", "install-a").token;
    let mut other = upload(vec![listen(1)]);
    other["library_id"] = json!("other");
    assert_eq!(host.upload(&token, &other).await.0, StatusCode::CONFLICT);
    assert_eq!(
        host.upload(&token, &json!({"listens": []})).await.0,
        StatusCode::BAD_REQUEST
    );
    let full = (0..MAX_UPLOAD_LISTENS as u32).map(listen).collect();
    assert_eq!(host.upload(&token, &upload(full)).await.0, StatusCode::OK);
    let over = (0..=MAX_UPLOAD_LISTENS as u32).map(listen).collect();
    assert_eq!(
        host.upload(&token, &upload(over)).await.0,
        StatusCode::BAD_REQUEST
    );
    let huge = json!({"library_id": "x".repeat(600 * 1024), "listens": []});
    assert_eq!(
        host.upload(&token, &huge).await.0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        host.upload("wrong", &upload(vec![])).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_host_that_shares_no_history_says_so() {
    let host = host(false).await;
    let token = host.pair("iPhone", "install-a").token;
    assert_eq!(
        host.upload(&token, &upload(vec![listen(1)])).await.0,
        StatusCode::NOT_IMPLEMENTED
    );
    assert_eq!(
        host.send("GET", "/v1/listens", &token, None).await.0,
        StatusCode::NOT_IMPLEMENTED
    );
    assert!(host.dir.path().join("Library.db").is_file());
}
