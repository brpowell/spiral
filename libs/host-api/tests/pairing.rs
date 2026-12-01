//! Pairing end to end: `POST /v1/pair` served by `serve_tls`, called by a
//! client that trusts the host only by its pinned key, as the iOS app will.

use rustls::pki_types::ServerName;
use serde_json::{json, Value};
use spiral_host_api::{
    router, serve_tls, ApproveEveryDevice, ConfirmFuture, DeviceAuth, DeviceStore, HostApi,
    HostFuture, HostIdentity, HostLibrary, HostLibraryError, Pairing, PairingConfig,
    PairingConfirm, PairingWindow, ServeConfig, WindowStatus, DEVICES_FILE,
};
use spiral_sync::{
    ChangesResponse, HostState, LibraryId, PairResponse, PairingInvite, PairingSecret, Rev,
    Snapshot, SyncCursor,
};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_rustls::client::TlsStream;

mod common;
use common::connector;

const LIBRARY_ID: &str = "018d0000-0000-7000-8000-00000000f1f0";
const HOST_NAME: &str = "Test host";

/// Answers the state route; the rest is never called here.
struct StateOnly;

impl HostLibrary for StateOnly {
    fn host_state(&self) -> HostFuture<'_, HostState> {
        Box::pin(async {
            Ok(HostState {
                library_id: LibraryId::new(LIBRARY_ID),
                rev: Rev(7),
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

/// Hands each confirmation to the test, which answers it.
struct AskTheTest(mpsc::UnboundedSender<(String, oneshot::Sender<bool>)>);

impl PairingConfirm for AskTheTest {
    fn confirm<'a>(&'a self, device_name: &'a str) -> ConfirmFuture<'a> {
        let (answer, answered) = oneshot::channel();
        let _ = self.0.send((device_name.to_string(), answer));
        Box::pin(async move { answered.await.unwrap_or(false) })
    }
}

/// The confirmations a server asked for, in order.
type Asks = Mutex<mpsc::UnboundedReceiver<(String, oneshot::Sender<bool>)>>;

struct Host {
    addr: SocketAddr,
    pin: [u8; 32],
    window: Arc<PairingWindow>,
    devices: Arc<DeviceStore>,
    devices_dir: TempDir,
    asks: Asks,
    _identity_dir: TempDir,
    _stop: oneshot::Sender<()>,
}

struct Setup {
    pairing: PairingConfig,
    serve: ServeConfig,
    /// Approve every device instead of asking the test.
    approve_all: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Setup {
            pairing: PairingConfig::default(),
            serve: ServeConfig::default(),
            approve_all: true,
        }
    }
}

async fn start(setup: Setup) -> Host {
    let identity_dir = tempfile::tempdir().unwrap();
    let identity = HostIdentity::load_or_create(identity_dir.path()).unwrap();
    let devices_dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(devices_dir.path()).unwrap());
    let window = Arc::new(PairingWindow::new(setup.pairing));
    let (asked, asks) = mpsc::unbounded_channel();
    let pairing = if setup.approve_all {
        Pairing::new(
            Arc::clone(&window),
            Arc::clone(&devices),
            ApproveEveryDevice,
            HOST_NAME,
        )
    } else {
        Pairing::new(
            Arc::clone(&window),
            Arc::clone(&devices),
            AskTheTest(asked),
            HOST_NAME,
        )
    };
    let app = router(
        HostApi::new(
            StateOnly,
            DeviceAuth::new(Arc::clone(&devices)),
            std::env::temp_dir().join("spiral-host-api-unused-cache"),
        )
        .with_pairing(pairing),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let tls = identity.server_config().unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let serve = setup.serve;
    tokio::spawn(async move {
        serve_tls(listener, tls, app, serve, async {
            let _ = stopped.await;
        })
        .await
        .unwrap()
    });
    Host {
        addr,
        pin: identity.spki_sha256(),
        window,
        devices,
        devices_dir,
        asks: Mutex::new(asks),
        _identity_dir: identity_dir,
        _stop: stop,
    }
}

impl Host {
    /// Opens the window and returns its invite, as the QR code shows it.
    fn invite(&self) -> PairingInvite {
        let opened = self.window.open().unwrap();
        PairingInvite {
            hosts: vec![self.addr.ip()],
            port: self.addr.port(),
            spki_sha256: self.pin,
            secret: opened.secret,
        }
    }

    /// Connects the way a client holding the invite does: to its address,
    /// trusting only its pin.
    async fn connect(&self) -> TlsStream<TcpStream> {
        self.connect_with(&[b"http/1.1"]).await.unwrap()
    }

    /// Connects offering `alpn`. An error when the host refuses.
    async fn connect_with(&self, alpn: &[&[u8]]) -> std::io::Result<TlsStream<TcpStream>> {
        let tcp = TcpStream::connect(self.addr).await?;
        let name = ServerName::try_from("spiral-host").unwrap();
        connector(self.pin, alpn).connect(name, tcp).await
    }

    /// The next confirmation the host asks for.
    async fn next_ask(&self) -> (String, oneshot::Sender<bool>) {
        tokio::time::timeout(Duration::from_secs(5), self.asks.lock().await.recv())
            .await
            .expect("the host should have asked to confirm")
            .unwrap()
    }
}

struct Reply {
    status: u16,
    /// The status line and headers.
    head: String,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }

    /// Whether the response says the connection closes after it.
    fn closes(&self) -> bool {
        self.head
            .lines()
            .any(|line| line.eq_ignore_ascii_case("connection: close"))
    }
}

/// Sends one HTTP/1.1 request on a keep-alive connection.
async fn send(
    io: &mut (impl AsyncWriteExt + Unpin),
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: spiral\r\n");
    if let Some(token) = token {
        head.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if let Some(body) = body {
        head.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    head.push_str("\r\n");
    head.push_str(body.unwrap_or_default());
    io.write_all(head.as_bytes()).await.unwrap();
}

/// Reads one response with a Content-Length body, or `None` if the
/// connection closed first.
async fn read_reply(io: &mut (impl AsyncRead + Unpin)) -> Option<Reply> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match io.read(&mut byte).await {
            Ok(1) => head.push(byte[0]),
            _ => return None,
        }
    }
    let head = String::from_utf8(head).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    let length: usize = head
        .lines()
        .find_map(|line| {
            let line = line.to_ascii_lowercase();
            line.strip_prefix("content-length:")
                .map(|v| v.trim().parse().unwrap())
        })
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    io.read_exact(&mut body).await.ok()?;
    Some(Reply {
        status,
        head,
        body: String::from_utf8(body).unwrap(),
    })
}

fn pair_body(secret: &PairingSecret, name: &str) -> String {
    json!({ "secret": secret, "device_name": name }).to_string()
}

/// `POST /v1/pair` on `io`.
async fn pair_on(io: &mut TlsStream<TcpStream>, secret: &PairingSecret, name: &str) -> Reply {
    send(io, "POST", "/v1/pair", None, Some(&pair_body(secret, name))).await;
    read_reply(io).await.expect("a pairing answer")
}

/// `POST /v1/pair` on a new connection.
async fn pair(host: &Host, secret: &PairingSecret, name: &str) -> Reply {
    pair_on(&mut host.connect().await, secret, name).await
}

async fn sync_state(io: &mut TlsStream<TcpStream>, token: &str) -> u16 {
    send(io, "GET", "/v1/sync/state", Some(token), None).await;
    read_reply(io).await.expect("a state answer").status
}

/// Whether the host closes `io` within `within`, sending nothing more.
async fn closes_within(io: &mut (impl AsyncRead + Unpin), within: Duration) -> bool {
    let mut rest = Vec::new();
    match tokio::time::timeout(within, io.read_to_end(&mut rest)).await {
        // A close without TLS close_notify counts too.
        Ok(_) => {
            assert!(rest.is_empty(), "{}", String::from_utf8_lossy(&rest));
            true
        }
        Err(_) => false,
    }
}

/// A host whose only connection slot can be held by one trusted connection,
/// asking the test to confirm.
fn one_slot(pairing: PairingConfig) -> Setup {
    Setup {
        pairing,
        serve: ServeConfig {
            max_connections: 1,
            max_untrusted_connections: 1,
            ..ServeConfig::default()
        },
        approve_all: false,
    }
}

/// Pairs on a connection the host refuses after accepting the secret (by
/// `refuse`), and checks that the 403 arrives, then the connection closes
/// and its slot is free again.
async fn refused_pairing_closes_its_connection(
    host: Host,
    refuse: impl AsyncFnOnce(oneshot::Sender<bool>),
) {
    let invite = host.invite();
    let secret = invite.secret.clone();
    let mut io = host.connect().await;
    let pairing = tokio::spawn(async move {
        let reply = pair_on(&mut io, &secret, "Phone").await;
        (reply, io)
    });
    let (_, answer) = host.next_ask().await;

    // The pairing connection is trusted now and holds the only slot.
    let refused = host.connect_with(&[b"http/1.1"]).await;
    let refused = match refused {
        Err(_) => true,
        Ok(mut io) => closes_within(&mut io, Duration::from_secs(5)).await,
    };
    assert!(refused, "the slot should be held while the user decides");

    refuse(answer).await;
    let (reply, mut io) = pairing.await.unwrap();
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert!(reply.closes(), "{}", reply.head);
    assert!(
        closes_within(&mut io, Duration::from_secs(5)).await,
        "a refused pairing's connection should close, not idle for 30 s"
    );

    // The slot is free, and a new pairing is unaffected.
    let reopened = host.invite();
    let mut io = host.connect().await;
    let second = tokio::spawn(async move { pair_on(&mut io, &reopened.secret, "Tablet").await });
    let (name, answer) = host.next_ask().await;
    assert_eq!(name, "Tablet");
    answer.send(true).unwrap();
    assert_eq!(second.await.unwrap().status, 200);
}

#[tokio::test]
async fn a_declined_pairing_closes_its_connection() {
    let host = start(one_slot(PairingConfig::default())).await;
    refused_pairing_closes_its_connection(host, async |answer| {
        answer.send(false).unwrap();
    })
    .await;
}

#[tokio::test]
async fn a_timed_out_confirmation_closes_its_connection() {
    let host = start(one_slot(PairingConfig {
        confirm_timeout: Duration::from_millis(300),
        ..PairingConfig::default()
    }))
    .await;
    refused_pairing_closes_its_connection(host, async |answer| {
        // Never answered: held until the host gives up, then dropped.
        tokio::time::sleep(Duration::from_millis(600)).await;
        drop(answer);
    })
    .await;
}

/// On HTTP/2 the 403 arrives whole, then the host ends the connection.
#[tokio::test]
async fn a_declined_http2_pairing_gets_its_answer_then_closes() {
    use http_body_util::BodyExt;
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let invite = host.invite();
    let tls = host.connect_with(&[b"h2"]).await.unwrap();
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
    let (sender, connection) = hyper::client::conn::http2::handshake(
        hyper_util::rt::TokioExecutor::new(),
        hyper_util::rt::TokioIo::new(tls),
    )
    .await
    .unwrap();
    let connection = tokio::spawn(connection);
    let request = axum::http::Request::post("https://spiral-host/v1/pair")
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(axum::body::Bytes::from(
            pair_body(&invite.secret, "Phone"),
        )))
        .unwrap();
    // Held open, so only the host can end the connection.
    let mut request_sender = sender.clone();
    let response = tokio::spawn(async move {
        let response = request_sender.send_request(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, body)
    });
    let (_, answer) = host.next_ask().await;
    answer.send(false).unwrap();
    let (status, body) = response.await.unwrap();
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({ "error": "pairing was not approved" })
    );
    tokio::time::timeout(Duration::from_secs(5), connection)
        .await
        .expect("the host should end the h2 connection")
        .unwrap()
        .unwrap();
    assert!(sender.is_closed());
}

fn random_secret() -> PairingSecret {
    PairingWindow::default().open().unwrap().secret
}

#[tokio::test]
async fn a_closed_window_answers_401() {
    let host = start(Setup::default()).await;
    let reply = pair(&host, &random_secret(), "Phone").await;
    assert_eq!(reply.status, 401, "{}", reply.body);
    assert_eq!(reply.json(), json!({ "error": "unauthorized" }));

    // Even a malformed body learns nothing more while it is closed.
    let mut io = host.connect().await;
    send(&mut io, "POST", "/v1/pair", None, Some("{")).await;
    assert_eq!(read_reply(&mut io).await.unwrap().status, 401);

    // A closed window doesn't count wrong secrets: opening it starts fresh.
    for _ in 0..10 {
        pair(&host, &random_secret(), "Phone").await;
    }
    let invite = host.invite();
    assert_eq!(pair(&host, &invite.secret, "Phone").await.status, 200);
}

#[tokio::test]
async fn the_right_secret_pairs_and_the_token_works() {
    let host = start(Setup::default()).await;
    // The invite goes through its QR text, as a client reads it.
    let invite = PairingInvite::parse(&host.invite().to_uri()).unwrap();
    assert_eq!(invite.spki_sha256, host.pin);

    let mut io = host.connect().await;
    let reply = pair_on(&mut io, &invite.secret, "  Bryan's\u{7} iPhone \n").await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let paired: PairResponse = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(paired.library_id, LibraryId::new(LIBRARY_ID));
    assert_eq!(paired.host_name, HOST_NAME);

    // The token works on the pairing connection and on a new one.
    assert_eq!(sync_state(&mut io, &paired.token).await, 200);
    assert_eq!(
        sync_state(&mut host.connect().await, &paired.token).await,
        200
    );
    assert_eq!(
        sync_state(&mut host.connect().await, "not-a-token").await,
        401
    );

    // The host lists it under the cleaned name, and the window closed.
    let devices = host.devices.list().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, paired.device_id);
    assert_eq!(devices[0].name, "Bryan's iPhone");
    assert_eq!(host.window.status(), WindowStatus::Closed);
}

#[tokio::test]
async fn the_secret_is_single_use() {
    let host = start(Setup::default()).await;
    let invite = host.invite();
    assert_eq!(pair(&host, &invite.secret, "Phone").await.status, 200);
    let again = pair(&host, &invite.secret, "Phone").await;
    assert_eq!(again.status, 401, "{}", again.body);
    assert_eq!(host.devices.list().unwrap().len(), 1);
}

#[tokio::test]
async fn an_expired_window_answers_401() {
    let host = start(Setup {
        pairing: PairingConfig {
            window_ttl: Duration::from_millis(200),
            ..PairingConfig::default()
        },
        ..Setup::default()
    })
    .await;
    let invite = host.invite();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pair(&host, &invite.secret, "Phone").await.status, 401);
    assert!(host.devices.list().unwrap().is_empty());
}

#[tokio::test]
async fn too_many_wrong_secrets_close_the_window() {
    let host = start(Setup::default()).await;
    let invite = host.invite();
    // Each on its own connection: the cap is per window, not per peer.
    for attempt in 1..=PairingConfig::default().max_wrong_secrets {
        let reply = pair(&host, &random_secret(), "Phone").await;
        assert_eq!(reply.status, 401, "attempt {attempt}: {}", reply.body);
    }
    assert_eq!(host.window.status(), WindowStatus::Closed);
    assert_eq!(pair(&host, &invite.secret, "Phone").await.status, 401);

    // Opening the window again replaces the secret and resets the count.
    let reopened = host.invite();
    assert_eq!(pair(&host, &invite.secret, "Phone").await.status, 401);
    assert_eq!(pair(&host, &reopened.secret, "Phone").await.status, 200);
}

#[tokio::test]
async fn a_bad_request_does_not_spend_the_secret() {
    let host = start(Setup::default()).await;
    let invite = host.invite();
    let mut io = host.connect().await;
    for body in [
        "{".to_string(),
        json!({ "secret": "short", "device_name": "Phone" }).to_string(),
        pair_body(&invite.secret, " \u{1b}\t"),
    ] {
        send(&mut io, "POST", "/v1/pair", None, Some(&body)).await;
        let reply = read_reply(&mut io).await.unwrap();
        assert_eq!(reply.status, 400, "{body}: {}", reply.body);
    }
    // Too large for the body limit.
    let huge = pair_body(&invite.secret, &"a".repeat(8 * 1024));
    send(&mut io, "POST", "/v1/pair", None, Some(&huge)).await;
    assert_eq!(read_reply(&mut io).await.unwrap().status, 413);

    assert_eq!(pair(&host, &invite.secret, "Phone").await.status, 200);
}

#[tokio::test]
async fn a_decline_is_403_and_closes_the_window() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let invite = host.invite();
    let secret = invite.secret.clone();
    let mut io = host.connect().await;
    let pairing = tokio::spawn(async move { pair_on(&mut io, &secret, "Phone").await });
    let (name, answer) = host.next_ask().await;
    assert_eq!(name, "Phone");
    answer.send(false).unwrap();
    let reply = pairing.await.unwrap();
    assert_eq!(reply.status, 403, "{}", reply.body);

    assert_eq!(host.window.status(), WindowStatus::Closed);
    assert_eq!(pair(&host, &invite.secret, "Phone").await.status, 401);
    assert!(host.devices.list().unwrap().is_empty());
}

#[tokio::test]
async fn no_answer_in_time_is_a_decline() {
    let host = start(Setup {
        pairing: PairingConfig {
            confirm_timeout: Duration::from_millis(200),
            ..PairingConfig::default()
        },
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let invite = host.invite();
    let secret = invite.secret.clone();
    let mut io = host.connect().await;
    let pairing = tokio::spawn(async move { pair_on(&mut io, &secret, "Phone").await });
    // Held, never answered.
    let _unanswered = host.next_ask().await;
    assert_eq!(pairing.await.unwrap().status, 403);
    assert_eq!(host.window.status(), WindowStatus::Closed);
}

#[tokio::test]
async fn a_second_attempt_while_one_waits_is_refused() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let invite = host.invite();
    let secret = invite.secret.clone();
    let mut io = host.connect().await;
    let first = tokio::spawn(async move { pair_on(&mut io, &secret, "Phone").await });
    let (_, answer) = host.next_ask().await;

    for secret in [invite.secret.clone(), random_secret()] {
        let second = pair(&host, &secret, "Intruder").await;
        assert_eq!(second.status, 409, "{}", second.body);
        assert_eq!(
            second.json(),
            json!({ "error": "another device is already pairing" })
        );
    }

    answer.send(true).unwrap();
    assert_eq!(first.await.unwrap().status, 200);
    let names: Vec<_> = host
        .devices
        .list()
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert_eq!(names, ["Phone"]);
}

/// The user takes longer to decide than an untrusted connection may live.
/// The right secret marked the connection trusted, so it isn't cut off.
#[tokio::test]
async fn a_slow_confirmation_outlives_the_untrusted_timeout() {
    let untrusted_timeout = Duration::from_millis(300);
    let host = start(Setup {
        serve: ServeConfig {
            untrusted_timeout,
            ..ServeConfig::default()
        },
        approve_all: false,
        ..Setup::default()
    })
    .await;

    // The timeout is real: a connection that sends nothing is closed.
    let mut idle = host.connect().await;
    let closed = tokio::time::timeout(Duration::from_secs(5), idle.read(&mut [0u8; 1])).await;
    assert!(matches!(closed, Ok(Ok(0) | Err(_))), "{closed:?}");

    let invite = host.invite();
    let secret = invite.secret.clone();
    let mut io = host.connect().await;
    let pairing = tokio::spawn(async move {
        let reply = pair_on(&mut io, &secret, "Phone").await;
        (reply, io)
    });
    let (_, answer) = host.next_ask().await;
    tokio::time::sleep(untrusted_timeout * 3).await;
    answer.send(true).unwrap();
    let (reply, mut io) = pairing.await.unwrap();
    assert_eq!(reply.status, 200, "{}", reply.body);
    let paired: PairResponse = serde_json::from_str(&reply.body).unwrap();
    // The same connection carries on.
    assert_eq!(sync_state(&mut io, &paired.token).await, 200);
}

#[tokio::test]
async fn a_revoked_token_fails_on_the_next_request() {
    let host = start(Setup::default()).await;
    let invite = host.invite();
    let paired: PairResponse =
        serde_json::from_str(&pair(&host, &invite.secret, "Phone").await.body).unwrap();

    let mut io = host.connect().await;
    assert_eq!(sync_state(&mut io, &paired.token).await, 200);
    assert!(host.devices.revoke(&paired.device_id).unwrap());
    // The same keep-alive connection, straight away.
    assert_eq!(sync_state(&mut io, &paired.token).await, 401);
    assert_eq!(
        sync_state(&mut host.connect().await, &paired.token).await,
        401
    );
    // And after a restart, from the file.
    let reopened = DeviceStore::open(host.devices_dir.path()).unwrap();
    assert!(reopened.list().unwrap().is_empty());
}

#[tokio::test]
async fn devices_db_never_holds_the_token() {
    let host = start(Setup::default()).await;
    let invite = host.invite();
    let paired: PairResponse =
        serde_json::from_str(&pair(&host, &invite.secret, "Phone").await.body).unwrap();
    assert!(host.devices_dir.path().join(DEVICES_FILE).exists());
    for entry in std::fs::read_dir(host.devices_dir.path()).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes
            .windows(paired.token.len())
            .any(|w| w == paired.token.as_bytes()));
    }
}

#[tokio::test]
async fn without_pairing_the_route_is_like_any_unknown_path() {
    let dir = tempfile::tempdir().unwrap();
    let app = router(HostApi::new(
        StateOnly,
        DeviceAuth::new(Arc::new(DeviceStore::open(dir.path()).unwrap())),
        std::env::temp_dir().join("spiral-host-api-unused-cache"),
    ));
    let response = tower::ServiceExt::oneshot(
        app,
        axum::http::Request::post("/v1/pair")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(pair_body(&random_secret(), "Phone")))
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), 401);
}
