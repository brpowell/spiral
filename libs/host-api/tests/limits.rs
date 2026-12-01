//! The router's request limits, over a fake library whose catalog reads wait
//! until the test opens a gate.

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use spiral_host_api::{
    router, DevTokenAuth, HostApi, HostFuture, HostLibrary, HostLibraryError, HostLimits,
};
use spiral_sync::{ChangesResponse, HostState, LibraryId, Rev, Snapshot, SyncCursor};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tower::ServiceExt;

const TOKEN: &str = "test-token-0123456789";
const LIBRARY_ID: &str = "018d0000-0000-7000-8000-00000000f1f0";
const TRACK: &str = "018d0000-0000-7000-8000-000000000001";
/// Many frames' worth, so the body is still streaming after the first.
const AUDIO_LEN: usize = 1024 * 1024;

/// `host_state` and `snapshot` report that they started, then wait for the
/// gate. `track_file` answers at once.
struct GatedLibrary {
    gate: watch::Receiver<bool>,
    entered: mpsc::UnboundedSender<&'static str>,
    audio: PathBuf,
}

impl GatedLibrary {
    async fn pass(&self, what: &'static str) {
        self.entered.send(what).unwrap();
        let mut gate = self.gate.clone();
        gate.wait_for(|open| *open).await.unwrap();
    }

    fn library_id() -> LibraryId {
        LibraryId::new(LIBRARY_ID.to_string())
    }
}

impl HostLibrary for GatedLibrary {
    fn host_state(&self) -> HostFuture<'_, HostState> {
        Box::pin(async {
            self.pass("state").await;
            Ok(HostState {
                library_id: Self::library_id(),
                rev: Rev(1),
                oldest_rev: Rev(0),
            })
        })
    }

    fn snapshot(&self) -> HostFuture<'_, Snapshot> {
        Box::pin(async {
            self.pass("snapshot").await;
            Ok(Snapshot {
                library_id: Self::library_id(),
                rev: Rev(1),
                tracks: Vec::new(),
                playlists: Vec::new(),
                playlist_tracks: Vec::new(),
                track_lyrics: Vec::new(),
                track_artwork: Vec::new(),
                artist_artwork: Vec::new(),
                playlist_artwork: Vec::new(),
                genre_settings: Vec::new(),
            })
        })
    }

    fn changes<'a>(&'a self, _cursor: &'a SyncCursor) -> HostFuture<'a, ChangesResponse> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }

    fn track_file<'a>(&'a self, track_id: &'a str) -> HostFuture<'a, Option<PathBuf>> {
        let path = (track_id == TRACK).then(|| self.audio.clone());
        Box::pin(async move { Ok(path) })
    }
}

struct Host {
    app: Router,
    gate: watch::Sender<bool>,
    entered: mpsc::UnboundedReceiver<&'static str>,
    audio: Vec<u8>,
    _dir: TempDir,
}

impl Host {
    fn new(limits: HostLimits) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let audio: Vec<u8> = (0..AUDIO_LEN).map(|i| (i % 251) as u8).collect();
        let audio_path = dir.path().join("track.flac");
        std::fs::write(&audio_path, &audio).unwrap();
        let (gate, gate_rx) = watch::channel(false);
        let (entered_tx, entered) = mpsc::unbounded_channel();
        let library = GatedLibrary {
            gate: gate_rx,
            entered: entered_tx,
            audio: audio_path,
        };
        let api = HostApi::new(library, DevTokenAuth::new(TOKEN), dir.path().join("cache"))
            .with_limits(limits);
        Host {
            app: router(api),
            gate,
            entered,
            audio,
            _dir: dir,
        }
    }

    fn open_gate(&self) {
        self.gate.send(true).unwrap();
    }

    /// Waits until `n` gated reads have started.
    async fn wait_entered(&mut self, n: usize) {
        for _ in 0..n {
            self.entered.recv().await.unwrap();
        }
    }

    async fn get(&self, uri: &str) -> Response {
        self.send(authed(Request::get(uri)).body(Body::empty()).unwrap())
            .await
    }

    async fn send(&self, request: Request<Body>) -> Response {
        self.app.clone().oneshot(request).await.unwrap()
    }

    /// Sends `uri` on its own task, so the test can go on while it waits.
    fn spawn_get(&self, uri: &str) -> JoinHandle<Response> {
        let app = self.app.clone();
        let request = authed(Request::get(uri)).body(Body::empty()).unwrap();
        tokio::spawn(async move { app.oneshot(request).await.unwrap() })
    }
}

fn authed(request: axum::http::request::Builder) -> axum::http::request::Builder {
    request.header("authorization", format!("Bearer {TOKEN}"))
}

fn limits() -> HostLimits {
    HostLimits::default()
}

/// The status, headers and JSON body of an error or JSON response.
async fn json(response: Response) -> (StatusCode, HeaderMap, Value) {
    let (parts, body) = response.into_parts();
    assert_eq!(
        parts.headers.get("content-type").unwrap(),
        "application/json"
    );
    let bytes = body.collect().await.unwrap().to_bytes();
    (
        parts.status,
        parts.headers,
        serde_json::from_slice(&bytes).unwrap(),
    )
}

async fn assert_busy(response: Response) {
    let (status, headers, body) = json(response).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(headers.get("retry-after").unwrap(), "1");
    assert_eq!(body, json!({ "error": "busy" }));
}

async fn assert_ok(response: Response) {
    let (status, _, body) = json(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_handler_that_does_not_answer_in_time_gets_503() {
    let mut host = Host::new(HostLimits {
        response_timeout: Duration::from_millis(100),
        max_in_flight: 1,
        ..limits()
    });
    let started = Instant::now();
    let (status, headers, body) = json(host.get("/v1/sync/state").await).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, json!({ "error": "timed out" }));
    assert!(headers.get("retry-after").is_none());
    assert!(started.elapsed() < Duration::from_secs(5));
    host.wait_entered(1).await;

    // The timed-out request gave its in-flight permit back: the next one
    // times out too, rather than being shed.
    let (_, _, body) = json(host.get("/v1/sync/state").await).await;
    assert_eq!(body, json!({ "error": "timed out" }));
}

#[tokio::test]
async fn a_streaming_body_outlives_the_timeout() {
    let timeout = Duration::from_millis(100);
    let host = Host::new(HostLimits {
        response_timeout: timeout,
        ..limits()
    });
    let response = host.get(&format!("/v1/tracks/{TRACK}/audio")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    let mut received = body
        .frame()
        .await
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap()
        .to_vec();
    assert!(received.len() < AUDIO_LEN, "the body is still streaming");

    // A client reading slowly, well past the timeout, still gets every byte.
    tokio::time::sleep(timeout * 3).await;
    received.extend_from_slice(&body.collect().await.unwrap().to_bytes());
    assert_eq!(received.len(), AUDIO_LEN);
    assert!(received == host.audio);
}

#[tokio::test]
async fn requests_past_the_in_flight_limit_are_shed() {
    let mut host = Host::new(HostLimits {
        max_in_flight: 2,
        ..limits()
    });
    let first = host.spawn_get("/v1/sync/state");
    let second = host.spawn_get("/v1/sync/snapshot");
    host.wait_entered(2).await;

    // Shed at once, on any route, not queued behind the two.
    assert_busy(host.get("/v1/sync/state").await).await;
    assert_busy(host.get(&format!("/v1/tracks/{TRACK}/audio")).await).await;

    host.open_gate();
    assert_ok(first.await.unwrap()).await;
    assert_ok(second.await.unwrap()).await;
    assert_ok(host.get("/v1/sync/state").await).await;
}

#[tokio::test]
async fn snapshots_past_their_limit_are_shed() {
    let mut host = Host::new(HostLimits {
        max_snapshots: 2,
        ..limits()
    });
    let first = host.spawn_get("/v1/sync/snapshot");
    let second = host.spawn_get("/v1/sync/snapshot");
    host.wait_entered(2).await;

    assert_busy(host.get("/v1/sync/snapshot").await).await;
    // Other routes still run.
    let audio = host.get(&format!("/v1/tracks/{TRACK}/audio")).await;
    assert_eq!(audio.status(), StatusCode::OK);

    host.open_gate();
    assert_ok(first.await.unwrap()).await;
    assert_ok(second.await.unwrap()).await;
    assert_ok(host.get("/v1/sync/snapshot").await).await;
}

#[tokio::test]
async fn a_snapshot_counts_until_its_body_is_dropped() {
    let host = Host::new(HostLimits {
        max_snapshots: 1,
        ..limits()
    });
    host.open_gate();
    let unread = host.get("/v1/sync/snapshot").await;
    assert_eq!(unread.status(), StatusCode::OK);
    assert_busy(host.get("/v1/sync/snapshot").await).await;

    drop(unread);
    assert_ok(host.get("/v1/sync/snapshot").await).await;
}

#[tokio::test]
async fn audio_streams_count_until_their_body_ends() {
    let host = Host::new(HostLimits {
        max_audio_streams: 1,
        ..limits()
    });
    let uri = format!("/v1/tracks/{TRACK}/audio");
    let streaming = host.get(&uri).await;
    assert_eq!(streaming.status(), StatusCode::OK);
    assert_busy(host.get(&uri).await).await;
    // The in-flight limit doesn't count a body that is streaming.
    host.open_gate();
    assert_ok(host.get("/v1/sync/state").await).await;

    // Read to the end, the stream gives its permit back.
    let bytes = streaming.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.len(), AUDIO_LEN);
    let dropped = host.get(&uri).await;
    assert_eq!(dropped.status(), StatusCode::OK);

    // So does a client that goes away mid-stream.
    drop(dropped);
    assert_eq!(host.get(&uri).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn an_oversized_body_gets_413() {
    let host = Host::new(HostLimits {
        max_body_bytes: 1024,
        ..limits()
    });
    host.open_gate();
    let with_body = |uri: &str, len: usize, auth: bool| {
        let mut request = Request::get(uri).header("content-length", len);
        if auth {
            request = authed(request);
        }
        request.body(Body::from(vec![b'x'; len])).unwrap()
    };

    for (uri, auth) in [
        ("/v1/sync/state", true),
        ("/v1/no/such/route", true),
        // Checked before auth: a token doesn't matter when the body can't be
        // read anyway, and routes outside auth get the same limit.
        ("/v1/sync/state", false),
    ] {
        let (status, _, body) = json(host.send(with_body(uri, 1025, auth)).await).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{uri}");
        assert_eq!(body, json!({ "error": "request body too large" }));
    }

    // At the limit is fine.
    assert_ok(host.send(with_body("/v1/sync/state", 1024, true)).await).await;
}

#[tokio::test]
async fn unauthenticated_requests_get_401_and_take_no_permit() {
    let mut host = Host::new(HostLimits {
        max_in_flight: 1,
        max_snapshots: 1,
        max_audio_streams: 1,
        ..limits()
    });
    // Every permit is taken: the one in-flight slot by a waiting snapshot,
    // which also holds the one snapshot slot, and the one audio slot by an
    // open stream (which stopped counting as in flight once it answered).
    let audio = host.get(&format!("/v1/tracks/{TRACK}/audio")).await;
    assert_eq!(audio.status(), StatusCode::OK);
    let snapshot = host.spawn_get("/v1/sync/snapshot");
    host.wait_entered(1).await;

    for uri in [
        "/v1/sync/state".to_string(),
        "/v1/sync/snapshot".to_string(),
        format!("/v1/tracks/{TRACK}/audio"),
    ] {
        for authorization in [None, Some("Bearer wrong-token")] {
            let mut request = Request::get(&uri);
            if let Some(value) = authorization {
                request = request.header("authorization", value);
            }
            let response = host.send(request.body(Body::empty()).unwrap()).await;
            let (status, headers, body) = json(response).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
            assert_eq!(headers.get("www-authenticate").unwrap(), "Bearer");
            assert_eq!(body, json!({ "error": "unauthorized" }));
        }
    }

    // The 401s left every permit where it was.
    assert_busy(host.get("/v1/sync/state").await).await;
    host.open_gate();
    assert_ok(snapshot.await.unwrap()).await;
    drop(audio);
    assert_ok(host.get("/v1/sync/snapshot").await).await;
    assert_eq!(
        host.get(&format!("/v1/tracks/{TRACK}/audio"))
            .await
            .status(),
        StatusCode::OK
    );
}
