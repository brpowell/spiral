//! Pairing end to end: `POST /v1/pair` and `POST /v1/pair/wait` served by
//! `serve_tls`, called by a client that trusts the host only by its pinned
//! key, as the iOS app does.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use rustls::pki_types::ServerName;
use serde_json::{json, Value};
use spiral_host_api::{
    router, serve_tls, ApproveEveryDevice, CloseReason, ConfirmFuture, DeviceAuth, DeviceStore,
    HostApi, HostFuture, HostIdentity, HostLibrary, HostLibraryError, HostLimits, Pairing,
    PairingConfig, PairingConfirm, PairingWindow, ServeConfig, WindowStatus, DEVICES_FILE,
};
use spiral_sync::{
    pairing_check_code, ChangesResponse, HostState, LibraryId, PairClaimResponse, PairRefused,
    PairRefusedReason, PairResponse, PairingInvite, PairingNonce, PairingSecret, Rev, Snapshot,
    SyncCursor,
};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_rustls::client::TlsStream;
use tower::ServiceExt;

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

/// Every test request sends this nonce, so a test can work out the code.
const NONCE: [u8; 32] = [7; 32];

impl PairingConfirm for AskTheTest {
    fn confirm<'a>(&'a self, device_name: &'a str, _check_code: &'a str) -> ConfirmFuture<'a> {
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
    /// Opens the window and returns its secret.
    fn open(&self) -> PairingSecret {
        self.window.open().unwrap().secret
    }

    /// Opens the window and returns its invite, as the QR code shows it.
    fn invite(&self) -> PairingInvite {
        let opened = self.window.open().unwrap();
        PairingInvite {
            hosts: vec![self.addr.ip()],
            port: self.addr.port(),
            spki_sha256: self.pin,
            local_name: None,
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
    json!({
        "secret": secret,
        "device_name": name,
        "nonce": PairingNonce::from_bytes(NONCE),
    })
    .to_string()
}

fn wait_body(secret: &PairingSecret, attempt: &Value) -> String {
    json!({ "secret": secret, "attempt": attempt }).to_string()
}

/// `POST /v1/pair` with `body` on `io`: the claim's answer.
async fn claim_with(io: &mut TlsStream<TcpStream>, body: &str) -> Reply {
    send(io, "POST", "/v1/pair", None, Some(body)).await;
    read_reply(io).await.expect("a claim answer")
}

/// `POST /v1/pair/wait` on `io` for the claim that answered `claimed`.
async fn wait_on(io: &mut TlsStream<TcpStream>, secret: &PairingSecret, claimed: &Reply) -> Reply {
    let body = wait_body(secret, &claimed.json()["attempt"]);
    send(io, "POST", "/v1/pair/wait", None, Some(&body)).await;
    read_reply(io).await.expect("a wait answer")
}

/// Claims with `body` on `io` and, once claimed (202), waits for the answer
/// on the same connection, as the iOS app does. The claim's answer if it was
/// refused, else the wait's.
async fn pair_with(io: &mut TlsStream<TcpStream>, secret: &PairingSecret, body: &str) -> Reply {
    let claimed = claim_with(io, body).await;
    if claimed.status != 202 {
        return claimed;
    }
    wait_on(io, secret, &claimed).await
}

/// Pairs on `io`: claim, then wait (see [`pair_with`]).
async fn pair_on(io: &mut TlsStream<TcpStream>, secret: &PairingSecret, name: &str) -> Reply {
    pair_with(io, secret, &pair_body(secret, name)).await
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
    // The prompt goes up at the claim; the wait follows on the same
    // connection and makes it trusted.
    tokio::time::sleep(Duration::from_millis(200)).await;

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
    let claim = axum::http::Request::post("https://spiral-host/v1/pair")
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(axum::body::Bytes::from(
            pair_body(&invite.secret, "Phone"),
        )))
        .unwrap();
    let mut request_sender = sender.clone();
    let claimed = request_sender.send_request(claim).await.unwrap();
    assert_eq!(claimed.status(), 202);
    let claimed: Value =
        serde_json::from_slice(&claimed.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let request = axum::http::Request::post("https://spiral-host/v1/pair/wait")
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(axum::body::Bytes::from(
            wait_body(&invite.secret, &claimed["attempt"]),
        )))
        .unwrap();
    // Held open, so only the host can end the connection.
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
        json!({ "error": "pairing was not approved", "reason": "declined" })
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

    // Wrong secrets never close anything: opening the window still works.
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
    assert_eq!(close_reason(&host), Some(CloseReason::Paired));
}

#[tokio::test]
async fn a_device_that_pairs_again_with_its_install_id_replaces_its_pairing() {
    let host = start(Setup::default()).await;
    let pair_as = |install_id: &'static str| {
        let host = &host;
        async move {
            let secret = host.open();
            let body = json!({
                "secret": secret,
                "device_name": "iPhone",
                "nonce": PairingNonce::from_bytes(NONCE),
                "install_id": install_id,
            })
            .to_string();
            let mut io = host.connect().await;
            let reply = pair_with(&mut io, &secret, &body).await;
            assert_eq!(reply.status, 200, "{}", reply.body);
            serde_json::from_str::<PairResponse>(&reply.body).unwrap()
        }
    };
    let first = pair_as("phone-install-1").await;
    // It forgot the host and scans a new code: one row, under its name.
    let again = pair_as("phone-install-1").await;
    assert_eq!(again.device_id, first.device_id);
    let names: Vec<_> = host
        .devices
        .list()
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert_eq!(names, ["iPhone"]);
    assert_eq!(
        sync_state(&mut host.connect().await, &first.token).await,
        401
    );
    assert_eq!(
        sync_state(&mut host.connect().await, &again.token).await,
        200
    );

    // Another phone with the same name is a second device.
    let other = pair_as("phone-install-2").await;
    assert_ne!(other.device_id, first.device_id);
    assert_eq!(host.devices.list().unwrap()[1].name, "iPhone (2)");
}

fn close_reason(host: &Host) -> Option<CloseReason> {
    host.window.subscribe().borrow().close_reason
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
    assert_eq!(close_reason(&host), Some(CloseReason::Expired));
}

/// M2: wrong secrets never close the window, however many and from
/// wherever: at the claim, the wait or the reconnect route. Anyone on the
/// LAN could otherwise switch pairing off.
#[tokio::test]
async fn a_flood_of_wrong_secrets_never_closes_the_window() {
    let host = start(Setup::default()).await;
    let phone: PairResponse =
        serde_json::from_str(&pair(&host, &host.open(), "Phone").await.body).unwrap();
    let invite = host.invite();
    let mut io = host.connect().await;
    let mut paired_io = host.connect().await;
    let attempt = json!(PairingNonce::from_bytes([1; 32]));
    for _ in 0..50 {
        let reply = claim_with(&mut io, &pair_body(&random_secret(), "Phone")).await;
        assert_eq!(reply.status, 401, "{}", reply.body);
        send(
            &mut io,
            "POST",
            "/v1/pair/wait",
            None,
            Some(&wait_body(&random_secret(), &attempt)),
        )
        .await;
        assert_eq!(read_reply(&mut io).await.unwrap().status, 401);
        let reply = reconnect(&mut paired_io, Some(&phone.token), &random_secret()).await;
        assert_eq!(reply.status, 410, "{}", reply.body);
    }
    assert!(matches!(host.window.status(), WindowStatus::Open { .. }));
    assert_eq!(close_reason(&host), None);
    assert_eq!(pair(&host, &invite.secret, "Tablet").await.status, 200);
}

#[tokio::test]
async fn a_bad_request_is_401_and_does_not_spend_the_secret() {
    let host = start(Setup::default()).await;
    let invite = host.invite();
    let mut io = host.connect().await;
    for body in [
        "{".to_string(),
        json!({ "secret": "short", "device_name": "Phone" }).to_string(),
        pair_body(&invite.secret, " \u{1b}\t"),
        pair_body(&invite.secret, "\u{3164}"),
    ] {
        send(&mut io, "POST", "/v1/pair", None, Some(&body)).await;
        let reply = read_reply(&mut io).await.unwrap();
        assert_eq!(reply.status, 401, "{body}: {}", reply.body);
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
    assert_eq!(
        reply.json(),
        json!({ "error": "pairing was not approved", "reason": "declined" })
    );
    let refused: PairRefused = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(refused.reason, PairRefusedReason::Declined);

    assert_eq!(host.window.status(), WindowStatus::Closed);
    assert_eq!(close_reason(&host), Some(CloseReason::Declined));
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
    let reply = pairing.await.unwrap();
    assert_eq!(reply.status, 403);
    assert_eq!(reply.json()["reason"], "timed_out");
    assert_eq!(host.window.status(), WindowStatus::Closed);
    assert_eq!(close_reason(&host), Some(CloseReason::NotConfirmed));
}

/// M1(a): someone who saw the QR code claims first, under the user's own
/// phone's name. When the real phone claims too, the window closes as
/// contested: the prompt is dropped, the first claim's wait hears
/// `contested`, and so does the phone. Nothing is paired.
#[tokio::test]
async fn a_second_claim_contests_the_window_and_both_are_refused() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let invite = host.invite();
    let secret = invite.secret.clone();
    let mut attacker = host.connect().await;
    let first = tokio::spawn(async move { pair_on(&mut attacker, &secret, "Phone").await });
    let (name, mut answer) = host.next_ask().await;
    assert_eq!(name, "Phone");

    // The real phone. Only a holder of the secret hears why.
    let phone = pair(&host, &invite.secret, "Phone").await;
    assert_eq!(phone.status, 403, "{}", phone.body);
    assert_eq!(
        phone.json(),
        json!({ "error": "pairing was not approved", "reason": "contested" })
    );
    let refused: PairRefused = serde_json::from_str(&phone.body).unwrap();
    assert_eq!(refused.reason, PairRefusedReason::Contested);

    // The prompt went away unanswered, and the first claim is refused.
    tokio::time::timeout(Duration::from_secs(3), answer.closed())
        .await
        .expect("the prompt should be dropped");
    let first = first.await.unwrap();
    assert_eq!(first.status, 403, "{}", first.body);
    assert_eq!(first.json()["reason"], "contested");
    assert!(first.closes(), "{}", first.head);
    assert_eq!(close_reason(&host), Some(CloseReason::Contested));
    assert!(host.devices.list().unwrap().is_empty());
    // A third try with the spent secret learns nothing.
    assert_eq!(pair(&host, &invite.secret, "Phone").await.status, 401);
    assert_eq!(pair(&host, &random_secret(), "Phone").await.status, 401);
}

/// The same when the first claim hasn't started waiting yet: its wait
/// still hears `contested`.
#[tokio::test]
async fn a_contest_before_the_first_wait_still_refuses_it() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let secret = host.open();
    let mut first = host.connect().await;
    let claimed = claim_with(&mut first, &pair_body(&secret, "Phone")).await;
    assert_eq!(claimed.status, 202, "{}", claimed.body);
    let (_, mut answer) = host.next_ask().await;
    assert_eq!(pair(&host, &secret, "Other").await.status, 403);
    tokio::time::timeout(Duration::from_secs(3), answer.closed())
        .await
        .expect("the prompt should be dropped");
    let reply = wait_on(&mut first, &secret, &claimed).await;
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert_eq!(reply.json()["reason"], "contested");
}

/// A wait with the secret but another attempt id, while a claim confirms,
/// is a second holder of the secret: it contests the window too. A second
/// wait for the same attempt is 409.
#[tokio::test]
async fn a_wait_with_another_attempt_contests_the_window() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let secret = host.open();
    let mut io = host.connect().await;
    let claimed = claim_with(&mut io, &pair_body(&secret, "Phone")).await;
    assert_eq!(claimed.status, 202);
    let _ask = host.next_ask().await;
    let waiting = {
        let secret = secret.clone();
        let attempt = claimed.json()["attempt"].clone();
        tokio::spawn(async move {
            send(
                &mut io,
                "POST",
                "/v1/pair/wait",
                None,
                Some(&wait_body(&secret, &attempt)),
            )
            .await;
            read_reply(&mut io).await.unwrap()
        })
    };
    // Give the wait time to attach.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut again = host.connect().await;
    let reply = wait_on(&mut again, &secret, &claimed).await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(host.window.status(), WindowStatus::Confirming);

    let mut other = host.connect().await;
    send(
        &mut other,
        "POST",
        "/v1/pair/wait",
        None,
        Some(&wait_body(
            &secret,
            &json!(PairingNonce::from_bytes([1; 32])),
        )),
    )
    .await;
    let reply = read_reply(&mut other).await.unwrap();
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert_eq!(reply.json()["reason"], "contested");
    let reply = waiting.await.unwrap();
    assert_eq!(reply.json()["reason"], "contested");
    assert_eq!(close_reason(&host), Some(CloseReason::Contested));
}

/// A paired device that scans a code someone else is claiming contests it:
/// two holders of the secret, so the prompt can't be trusted.
#[tokio::test]
async fn a_reconnect_with_the_secret_contests_a_confirming_window() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let secret = host.open();
    let pairing = {
        let secret = secret.clone();
        let mut io = host.connect().await;
        tokio::spawn(async move { pair_on(&mut io, &secret, "Phone").await })
    };
    let (_, mut answer) = host.next_ask().await;
    let reply = reconnect(&mut host.connect().await, Some(&phone.token), &secret).await;
    assert_eq!(reply.status, 410, "{}", reply.body);
    tokio::time::timeout(Duration::from_secs(3), answer.closed())
        .await
        .expect("the prompt should be dropped");
    assert_eq!(pairing.await.unwrap().json()["reason"], "contested");
    assert_eq!(close_reason(&host), Some(CloseReason::Contested));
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

async fn unpair_self(io: &mut TlsStream<TcpStream>, token: Option<&str>) -> Option<Reply> {
    send(io, "DELETE", "/v1/devices/self", token, None).await;
    read_reply(io).await
}

/// `PUT /v1/devices/self` with `body` on `io`.
async fn hello(io: &mut TlsStream<TcpStream>, token: Option<&str>, body: &str) -> Reply {
    send(io, "PUT", "/v1/devices/self", token, Some(body)).await;
    read_reply(io).await.expect("a hello answer")
}

#[tokio::test]
async fn a_device_says_its_name_when_it_connects() {
    let host = start(Setup::default()).await;
    let phone: PairResponse =
        serde_json::from_str(&pair(&host, &host.open(), "Phone").await.body).unwrap();
    let tablet: PairResponse =
        serde_json::from_str(&pair(&host, &host.open(), "Tablet").await.body).unwrap();
    let names = || -> Vec<String> {
        host.devices
            .list()
            .unwrap()
            .into_iter()
            .map(|d| d.name)
            .collect()
    };

    // Without a token: 401, nothing renamed.
    let reply = hello(&mut host.connect().await, None, r#"{"device_name":"x"}"#).await;
    assert_eq!(reply.status, 401);

    // Renamed on the phone: the host follows, and the connection stays usable.
    let mut io = host.connect().await;
    let reply = hello(
        &mut io,
        Some(&phone.token),
        // Later fields are ignored.
        r#"{"device_name":"  Bryan's iPhone ","app_version":"2.0"}"#,
    )
    .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert_eq!(sync_state(&mut io, &phone.token).await, 200);
    assert_eq!(names(), ["Bryan's iPhone", "Tablet"]);

    // A name another device has is numbered, as at pairing.
    let reply = hello(
        &mut host.connect().await,
        Some(&tablet.token),
        r#"{"device_name":"bryan's iphone"}"#,
    )
    .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert_eq!(names(), ["Bryan's iPhone", "bryan's iphone (2)"]);

    // Nothing visible, or no name at all: 400, nothing renamed.
    for body in [r#"{"device_name":" \u200b "}"#, "{}", "not json"] {
        let reply = hello(&mut host.connect().await, Some(&phone.token), body).await;
        assert_eq!(reply.status, 400, "{body}: {}", reply.body);
    }
    assert_eq!(names(), ["Bryan's iPhone", "bryan's iphone (2)"]);
}

/// L2: a device may change its name only once per rename interval; a change
/// sooner is 429 with `Retry-After` and changes nothing. Sending the name it
/// has is always fine, and other devices aren't held back.
#[tokio::test]
async fn renames_are_rate_limited_per_device() {
    let host = start(Setup::default()).await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let tablet = host.devices.issue("Tablet", None).unwrap();
    let mut changes = host.devices.subscribe();
    changes.mark_unchanged();
    let mut io = host.connect().await;
    let reply = hello(&mut io, Some(&phone.token), r#"{"device_name":"Phone 2"}"#).await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(changes.has_changed().unwrap());
    changes.mark_unchanged();
    for name in ["Phone 3", "Phone 4", "Phone 5"] {
        let reply = hello(
            &mut io,
            Some(&phone.token),
            &json!({ "device_name": name }).to_string(),
        )
        .await;
        assert_eq!(reply.status, 429, "{}", reply.body);
        let retry: u64 = reply
            .head
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("retry-after:")
                    .map(|v| v.trim().parse().unwrap())
            })
            .expect("a Retry-After header");
        assert!((1..=10).contains(&retry), "{retry}");
    }
    // Its name as it is: fine, and no change to tell anyone about.
    let reply = hello(&mut io, Some(&phone.token), r#"{"device_name":"Phone 2"}"#).await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!changes.has_changed().unwrap());
    // Another device renames freely.
    let reply = hello(&mut io, Some(&tablet.token), r#"{"device_name":"iPad"}"#).await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    let names: Vec<_> = host
        .devices
        .list()
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert_eq!(names, ["Phone 2", "iPad"]);
}

/// The hold lifts once the rename interval has passed.
#[tokio::test(start_paused = true)]
async fn a_rename_is_allowed_again_after_the_interval() {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let phone = devices.issue("Phone", None).unwrap();
    let app = router(
        HostApi::new(
            StateOnly,
            DeviceAuth::new(Arc::clone(&devices)),
            std::env::temp_dir().join("spiral-host-api-unused-cache"),
        )
        .with_pairing(Pairing::new(
            Arc::new(PairingWindow::default()),
            Arc::clone(&devices),
            ApproveEveryDevice,
            HOST_NAME,
        )),
    );
    let rename = |name: &str| {
        Request::put("/v1/devices/self")
            .header("authorization", format!("Bearer {}", phone.token))
            .header("content-type", "application/json")
            .body(Body::from(json!({ "device_name": name }).to_string()))
            .unwrap()
    };
    assert_eq!(call(&app, rename("A")).await, StatusCode::NO_CONTENT);
    tokio::time::advance(HostLimits::default().rename_interval - Duration::from_secs(1)).await;
    assert_eq!(call(&app, rename("B")).await, StatusCode::TOO_MANY_REQUESTS);
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(call(&app, rename("B")).await, StatusCode::NO_CONTENT);
    assert_eq!(devices.list().unwrap()[0].name, "B");
}

/// `POST /v1/devices/self/reconnect` with the code's `secret` on `io`.
async fn reconnect(
    io: &mut TlsStream<TcpStream>,
    token: Option<&str>,
    secret: &PairingSecret,
) -> Reply {
    let body = json!({ "secret": secret }).to_string();
    send(io, "POST", "/v1/devices/self/reconnect", token, Some(&body)).await;
    read_reply(io).await.expect("a reconnect answer")
}

#[tokio::test]
async fn a_paired_device_scanning_the_code_closes_it_as_reconnected() {
    let host = start(Setup::default()).await;
    let phone: PairResponse =
        serde_json::from_str(&pair(&host, &host.open(), "Phone").await.body).unwrap();
    let secret = host.open();

    // Without a token: 401, and the code stays open.
    let reply = reconnect(&mut host.connect().await, None, &secret).await;
    assert_eq!(reply.status, 401);
    assert!(matches!(host.window.status(), WindowStatus::Open { .. }));

    // A code that isn't the open one: 410, and the code stays open.
    let reply = reconnect(
        &mut host.connect().await,
        Some(&phone.token),
        &random_secret(),
    )
    .await;
    assert_eq!(reply.status, 410, "{}", reply.body);
    assert!(matches!(host.window.status(), WindowStatus::Open { .. }));

    let mut io = host.connect().await;
    let reply = reconnect(&mut io, Some(&phone.token), &secret).await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    let state = host.window.subscribe().borrow().clone();
    assert_eq!(state.close_reason, Some(CloseReason::Reconnected));
    assert_eq!(state.device_id.as_deref(), Some(phone.device_id.as_str()));
    // Nothing new is paired, and the connection stays usable.
    assert_eq!(host.devices.list().unwrap().len(), 1);
    assert_eq!(sync_state(&mut io, &phone.token).await, 200);

    // The code is spent.
    let reply = reconnect(&mut host.connect().await, Some(&phone.token), &secret).await;
    assert_eq!(reply.status, 410, "{}", reply.body);
}

/// `DELETE /v1/devices/self` removes the caller's own device and nothing
/// else, and its token stops working at once.
#[tokio::test]
async fn a_device_unpairs_itself_and_only_itself() {
    let host = start(Setup::default()).await;
    let phone: PairResponse =
        serde_json::from_str(&pair(&host, &host.open(), "Phone").await.body).unwrap();
    let tablet: PairResponse =
        serde_json::from_str(&pair(&host, &host.open(), "Tablet").await.body).unwrap();
    let mut changes = host.devices.subscribe();
    changes.mark_unchanged();

    // No token, or a wrong one: 401, nothing removed.
    for token in [None, Some("not-a-token")] {
        let reply = unpair_self(&mut host.connect().await, token).await.unwrap();
        assert_eq!(reply.status, 401);
    }
    assert_eq!(host.devices.list().unwrap().len(), 2);

    let mut io = host.connect().await;
    assert_eq!(sync_state(&mut io, &phone.token).await, 200);
    let reply = unpair_self(&mut io, Some(&phone.token)).await.unwrap();
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(reply.closes());
    assert!(closes_within(&mut io, Duration::from_secs(2)).await);
    assert!(changes.has_changed().unwrap());

    let left = host.devices.list().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, tablet.device_id);
    assert_eq!(
        sync_state(&mut host.connect().await, &phone.token).await,
        401
    );
    assert_eq!(
        sync_state(&mut host.connect().await, &tablet.token).await,
        200
    );
    // Once gone, the token is just a wrong one.
    let reply = unpair_self(&mut host.connect().await, Some(&phone.token))
        .await
        .unwrap();
    assert_eq!(reply.status, 401);
    assert_eq!(host.devices.list().unwrap().len(), 1);
}

/// A valid token for no paired device (a development token) has nothing
/// to remove: 404.
#[tokio::test]
async fn unpairing_a_token_with_no_device_is_404() {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    devices.issue("Phone", None).unwrap();
    let app = router(
        HostApi::new(
            StateOnly,
            spiral_host_api::DevTokenAuth::new("dev-token"),
            std::env::temp_dir().join("spiral-host-api-unused-cache"),
        )
        .with_pairing(Pairing::new(
            Arc::new(PairingWindow::default()),
            Arc::clone(&devices),
            ApproveEveryDevice,
            HOST_NAME,
        )),
    );
    let request = Request::delete("/v1/devices/self")
        .header("authorization", "Bearer dev-token")
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(&app, request).await, StatusCode::NOT_FOUND);
    assert_eq!(devices.list().unwrap().len(), 1);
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
    // And from the file, so it holds after a restart. (A second store
    // can't open it while the server's is open; read it directly.)
    let file = rusqlite::Connection::open(host.devices_dir.path().join(DEVICES_FILE)).unwrap();
    let rows: i64 = file
        .query_row("SELECT count(*) FROM devices", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn devices_db_never_holds_the_token() {
    let host = start(Setup::default()).await;
    let invite = host.invite();
    let paired: PairResponse =
        serde_json::from_str(&pair(&host, &invite.secret, "Phone").await.body).unwrap();
    assert!(host.devices_dir.path().join(DEVICES_FILE).exists());
    for entry in std::fs::read_dir(host.devices_dir.path()).unwrap() {
        let path = entry.unwrap().path();
        // The running store holds a lock on this one, which on Windows also stops reads.
        if path.extension().is_some_and(|ext| ext == "lock") {
            assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
            continue;
        }
        let bytes = std::fs::read(path).unwrap();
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

/// `GET /v1/sync/state` on `io`: its status, or `None` if the connection
/// closed first.
async fn try_sync_state(io: &mut TlsStream<TcpStream>, token: &str) -> Option<u16> {
    send(io, "GET", "/v1/sync/state", Some(token), None).await;
    read_reply(io).await.map(|reply| reply.status)
}

/// Whether the host turns a new connection away, as it does when every
/// slot is trusted.
async fn newcomer_refused(host: &Host) -> bool {
    match host.connect_with(&[b"http/1.1"]).await {
        Err(_) => true,
        Ok(mut io) => closes_within(&mut io, Duration::from_secs(2)).await,
    }
}

/// The router alone, for tests that need no TLS.
fn bare_app(window: Arc<PairingWindow>, confirm: impl PairingConfirm) -> (Router, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
    let app = router(
        HostApi::new(
            StateOnly,
            DeviceAuth::new(Arc::clone(&devices)),
            std::env::temp_dir().join("spiral-host-api-unused-cache"),
        )
        .with_pairing(Pairing::new(window, devices, confirm, HOST_NAME)),
    );
    (app, dir)
}

async fn call(app: &Router, request: Request<Body>) -> StatusCode {
    app.clone().oneshot(request).await.unwrap().status()
}

fn post_pair(content_type: &str, body: String) -> Request<Body> {
    Request::post("/v1/pair")
        .header("content-type", content_type)
        .body(Body::from(body))
        .unwrap()
}

fn post_wait(body: String) -> Request<Body> {
    Request::post("/v1/pair/wait")
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap()
}

/// A status and its JSON body (`null` for none).
async fn call_json(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 16)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

/// Claims on the bare router: the claim's status and its answer.
async fn claim_bare(app: &Router, secret: &PairingSecret, name: &str) -> (StatusCode, Value) {
    call_json(app, post_pair("application/json", pair_body(secret, name))).await
}

/// Claims and waits on the bare router: the claim's status if it was
/// refused, else the wait's.
async fn pair_bare(app: &Router, secret: &PairingSecret, name: &str) -> StatusCode {
    let (status, claimed) = claim_bare(app, secret, name).await;
    if status != StatusCode::ACCEPTED {
        return status;
    }
    call(app, post_wait(wait_body(secret, &claimed["attempt"]))).await
}

/// A revoked device's connection loses its trust on its next request and
/// closes after the 401, so it can't hold a slot with cheap 401s. Another
/// device's trusted connection is unaffected.
#[tokio::test]
async fn a_revoked_device_loses_its_connection_and_slot() {
    let host = start(Setup {
        serve: ServeConfig {
            max_connections: 2,
            max_untrusted_connections: 2,
            ..ServeConfig::default()
        },
        ..Setup::default()
    })
    .await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let tablet = host.devices.issue("Tablet", None).unwrap();
    let mut phone_io = host.connect().await;
    let mut tablet_io = host.connect().await;
    assert_eq!(sync_state(&mut phone_io, &phone.token).await, 200);
    assert_eq!(sync_state(&mut tablet_io, &tablet.token).await, 200);
    // Both slots are trusted: a newcomer is turned away.
    assert!(newcomer_refused(&host).await);

    assert!(host.devices.revoke(&tablet.device.id).unwrap());
    send(
        &mut tablet_io,
        "GET",
        "/v1/sync/state",
        Some(&tablet.token),
        None,
    )
    .await;
    let reply = read_reply(&mut tablet_io).await.unwrap();
    assert_eq!(reply.status, 401);
    assert!(reply.closes(), "{}", reply.head);
    assert!(closes_within(&mut tablet_io, Duration::from_secs(5)).await);

    // The phone's connection carries on, and a newcomer gets the slot.
    assert_eq!(sync_state(&mut phone_io, &phone.token).await, 200);
    let mut newcomer = host.connect().await;
    assert_eq!(sync_state(&mut newcomer, &phone.token).await, 200);
    assert_eq!(sync_state(&mut phone_io, &phone.token).await, 200);
}

/// L1: one device's token holds at most its share of trusted connections.
/// Its next connection is refused (503) and closed, and another device
/// still gets a slot.
#[tokio::test]
async fn one_device_cant_take_every_connection_slot() {
    let host = start(Setup {
        serve: ServeConfig {
            max_connections: 4,
            max_untrusted_connections: 4,
            max_trusted_per_device: 2,
            ..ServeConfig::default()
        },
        ..Setup::default()
    })
    .await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let tablet = host.devices.issue("Tablet", None).unwrap();
    let mut held = Vec::new();
    for _ in 0..2 {
        let mut io = host.connect().await;
        assert_eq!(sync_state(&mut io, &phone.token).await, 200);
        held.push(io);
    }
    let mut third = host.connect().await;
    send(
        &mut third,
        "GET",
        "/v1/sync/state",
        Some(&phone.token),
        None,
    )
    .await;
    let reply = read_reply(&mut third).await.unwrap();
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert!(reply.closes(), "{}", reply.head);
    assert!(closes_within(&mut third, Duration::from_secs(5)).await);

    // The phone's own connections carry on, and the tablet gets in.
    assert_eq!(sync_state(&mut held[0], &phone.token).await, 200);
    let mut tablet_io = host.connect().await;
    assert_eq!(sync_state(&mut tablet_io, &tablet.token).await, 200);
    // Once the phone lets one go, it may open another.
    drop(held.pop());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut again = host.connect().await;
    assert_eq!(sync_state(&mut again, &phone.token).await, 200);
}

/// Failures on other connections, trusted or not, leave a trusted
/// connection alone; an untrusted connection's 401 doesn't close it.
#[tokio::test]
async fn auth_failures_elsewhere_leave_a_trusted_connection_alone() {
    let host = start(Setup::default()).await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let mut phone_io = host.connect().await;
    assert_eq!(sync_state(&mut phone_io, &phone.token).await, 200);

    let mut stranger = host.connect().await;
    for _ in 0..3 {
        send(&mut stranger, "GET", "/v1/sync/state", Some("wrong"), None).await;
        let reply = read_reply(&mut stranger).await.unwrap();
        assert_eq!(reply.status, 401);
        assert!(
            !reply.closes(),
            "an untrusted connection has no trust to lose"
        );
    }
    // Another trusted connection that fails is closed; this one isn't.
    let mut other = host.connect().await;
    assert_eq!(sync_state(&mut other, &phone.token).await, 200);
    assert_eq!(try_sync_state(&mut other, "wrong").await, Some(401));
    assert_eq!(try_sync_state(&mut other, &phone.token).await, None);
    assert_eq!(sync_state(&mut phone_io, &phone.token).await, 200);
}

/// A paired device pairing again on its authenticated connection, and
/// declined, keeps that connection: the pairing granted it no trust.
#[tokio::test]
async fn a_refused_repair_keeps_an_authenticated_connection() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let secret = host.open();
    let mut io = host.connect().await;
    let pairing = tokio::spawn(async move {
        let reply = pair_on(&mut io, &secret, "Phone").await;
        (reply, io)
    });
    host.next_ask().await.1.send(true).unwrap();
    let (reply, mut io) = pairing.await.unwrap();
    let paired: PairResponse = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(sync_state(&mut io, &paired.token).await, 200);

    let again = host.open();
    let pairing = tokio::spawn(async move {
        let reply = pair_on(&mut io, &again, "Phone").await;
        (reply, io)
    });
    host.next_ask().await.1.send(false).unwrap();
    let (reply, mut io) = pairing.await.unwrap();
    assert_eq!(reply.status, 403);
    assert!(!reply.closes(), "{}", reply.head);
    assert_eq!(sync_state(&mut io, &paired.token).await, 200);
}

/// Other methods on `/v1/pair` answer 401, like any path without a token,
/// so they don't reveal that pairing is set up.
#[tokio::test]
async fn other_methods_on_the_pair_route_answer_401() {
    let window = Arc::new(PairingWindow::default());
    let (app, _dir) = bare_app(Arc::clone(&window), ApproveEveryDevice);
    for open in [false, true] {
        if open {
            window.open().unwrap();
        }
        for method in ["GET", "PUT", "DELETE", "PATCH", "HEAD"] {
            let request = Request::builder()
                .method(method)
                .uri("/v1/pair")
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                call(&app, request).await,
                StatusCode::UNAUTHORIZED,
                "{method} /v1/pair, open: {open}"
            );
        }
    }
}

/// Without the secret, every window state answers the same 401, at the claim
/// and at the wait: closed, open (bad body, wrong content type, empty name)
/// and confirming (another secret). Only the secret itself hears more.
#[tokio::test]
async fn the_window_state_is_hidden_without_the_secret() {
    let window = Arc::new(PairingWindow::default());
    let (asked, mut asks) = mpsc::unbounded_channel();
    let (app, _dir) = bare_app(Arc::clone(&window), AskTheTest(asked));
    let attempt = json!(PairingNonce::from_bytes([1; 32]));
    let probes = || {
        [
            post_pair("application/json", "{".into()),
            post_pair("text/plain", pair_body(&random_secret(), "x")),
            post_pair("application/json", pair_body(&random_secret(), "")),
            post_pair("application/json", pair_body(&random_secret(), "\u{3164}")),
            post_pair(
                "application/json",
                json!({ "secret": random_secret(), "device_name": "x" }).to_string(),
            ),
            post_pair("application/json", pair_body(&random_secret(), "x")),
            post_wait("{".into()),
            post_wait(json!({ "secret": random_secret() }).to_string()),
            post_wait(wait_body(&random_secret(), &attempt)),
        ]
    };
    let probe_all = async |app: &Router| {
        for probe in probes() {
            let response = app.clone().oneshot(probe).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                .await
                .unwrap();
            // The same bare 401 as any route: no reason, nothing of the window.
            assert_eq!(&body[..], br#"{"error":"unauthorized"}"#);
        }
    };

    probe_all(&app).await;
    let secret = window.open().unwrap().secret;
    probe_all(&app).await;
    assert!(matches!(window.status(), WindowStatus::Open { .. }));

    let (status, claimed) = claim_bare(&app, &secret, "Phone").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let pending = tokio::spawn({
        let app = app.clone();
        let body = wait_body(&secret, &claimed["attempt"]);
        async move { call(&app, post_wait(body)).await }
    });
    let (_, answer) = asks.recv().await.unwrap();
    probe_all(&app).await;
    assert_eq!(window.status(), WindowStatus::Confirming);
    answer.send(false).unwrap();
    assert_eq!(pending.await.unwrap(), StatusCode::FORBIDDEN);
    probe_all(&app).await;
    // The spent secret is just another wrong one now.
    assert_eq!(
        claim_bare(&app, &secret, "Phone").await.0,
        StatusCode::UNAUTHORIZED
    );
}

/// Malformed bodies, wrong content types, empty names and wrong secrets
/// never close the window or spend the secret.
#[tokio::test]
async fn nothing_but_the_secret_touches_the_window() {
    let window = Arc::new(PairingWindow::default());
    let (app, _dir) = bare_app(Arc::clone(&window), ApproveEveryDevice);
    let secret = window.open().unwrap().secret;
    for _ in 0..20 {
        call(&app, post_pair("application/json", "{".into())).await;
        call(
            &app,
            post_pair("text/plain", pair_body(&random_secret(), "x")),
        )
        .await;
        call(
            &app,
            post_pair("application/json", pair_body(&random_secret(), " ")),
        )
        .await;
        call(
            &app,
            post_pair("application/json", pair_body(&random_secret(), "x")),
        )
        .await;
    }
    assert!(matches!(window.status(), WindowStatus::Open { .. }));
    assert_eq!(pair_bare(&app, &secret, "x").await, StatusCode::OK);
}

/// A name that renders as nothing never reaches the host's prompt, and
/// doesn't spend the secret.
#[tokio::test]
async fn an_invisible_name_never_reaches_the_prompt() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let secret = host.open();
    for name in ["\u{3164}", "\u{2800}", "\u{FE0F}", "\u{202E}\u{200B}"] {
        assert_eq!(pair(&host, &secret, name).await.status, 401);
    }
    assert!(host.asks.lock().await.try_recv().is_err());
    assert!(matches!(host.window.status(), WindowStatus::Open { .. }));
}

/// 30 HTTP/2 streams and 6 HTTP/1 connections claim with the right secret at
/// once. One claims the window, the next contests it, and the rest find it
/// closed. The user is asked once, the question is dropped, and nothing is
/// paired.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn racing_claims_contest_the_window_and_pair_nothing() {
    use http_body_util::BodyExt;
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let secret = host.open();
    let tls = host.connect_with(&[b"h2"]).await.unwrap();
    let (sender, connection) = hyper::client::conn::http2::handshake(
        hyper_util::rt::TokioExecutor::new(),
        hyper_util::rt::TokioIo::new(tls),
    )
    .await
    .unwrap();
    tokio::spawn(connection);
    let mut h1 = Vec::new();
    for _ in 0..6 {
        h1.push(host.connect().await);
    }
    let go = Arc::new(tokio::sync::Barrier::new(36));
    let mut tasks = Vec::new();
    for _ in 0..30 {
        let mut sender = sender.clone();
        let body = pair_body(&secret, "h2");
        let go = Arc::clone(&go);
        tasks.push(tokio::spawn(async move {
            let request = Request::post("https://spiral-host/v1/pair")
                .header("content-type", "application/json")
                .body(http_body_util::Full::new(axum::body::Bytes::from(body)))
                .unwrap();
            go.wait().await;
            match sender.send_request(request).await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    let _ = response.into_body().collect().await;
                    status
                }
                Err(_) => 0,
            }
        }));
    }
    for mut io in h1 {
        let body = pair_body(&secret, "h1");
        let go = Arc::clone(&go);
        tasks.push(tokio::spawn(async move {
            go.wait().await;
            claim_with(&mut io, &body).await.status
        }));
    }
    let (_, mut answer) = host.next_ask().await;
    let mut statuses = Vec::new();
    for task in tasks {
        statuses.push(task.await.unwrap());
    }
    let count = |status| statuses.iter().filter(|&&s| s == status).count();
    assert_eq!(count(202), 1, "{statuses:?}");
    assert_eq!(count(403), 1, "{statuses:?}");
    assert_eq!(count(401), 34, "{statuses:?}");
    tokio::time::timeout(Duration::from_secs(3), answer.closed())
        .await
        .expect("the prompt should be dropped");
    assert!(
        host.asks.lock().await.try_recv().is_err(),
        "the user must be asked only once"
    );
    assert!(host.devices.list().unwrap().is_empty());
    assert_eq!(close_reason(&host), Some(CloseReason::Contested));
}

/// Reopening or closing the window while the user decides refuses the
/// waiting claim, whatever the user answers, and leaves a new window alone.
#[tokio::test]
async fn reopen_or_close_during_confirmation_issues_nothing() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    for reopen in [true, false] {
        let secret = host.open();
        let mut io = host.connect().await;
        let pairing = tokio::spawn(async move { pair_on(&mut io, &secret, "Phone").await });
        let (_, answer) = host.next_ask().await;
        let fresh = if reopen {
            Some(host.open())
        } else {
            host.window.close();
            None
        };
        // The device was told already; the answer may find no one waiting.
        let _ = answer.send(true);
        let reply = pairing.await.unwrap();
        assert_eq!(reply.status, 403, "{}", reply.body);
        assert_eq!(reply.json()["reason"], "window_closed");
        assert!(host.devices.list().unwrap().is_empty());
        if let Some(fresh) = fresh {
            assert!(matches!(host.window.status(), WindowStatus::Open { .. }));
            let mut io = host.connect().await;
            let pairing = tokio::spawn(async move { pair_on(&mut io, &fresh, "Tablet").await });
            let (name, answer) = host.next_ask().await;
            assert_eq!(name, "Tablet");
            answer.send(false).unwrap();
            assert_eq!(pairing.await.unwrap().status, 403);
        }
    }
}

/// A device waiting for the user hears `window_closed` as soon as the host
/// closes or reopens the window, not after the confirm timeout.
#[tokio::test]
async fn a_close_during_confirmation_answers_at_once() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    for reopen in [false, true] {
        let secret = host.open();
        let mut io = host.connect().await;
        let pairing = tokio::spawn(async move { pair_on(&mut io, &secret, "Phone").await });
        let (_, _unanswered) = host.next_ask().await;
        if reopen {
            host.open();
        } else {
            host.window.close();
        }
        let reply = tokio::time::timeout(Duration::from_secs(5), pairing)
            .await
            .expect("answered well before the 60 s confirm timeout")
            .unwrap();
        assert_eq!(reply.status, 403);
        assert_eq!(reply.json()["reason"], "window_closed");
        assert!(host.devices.list().unwrap().is_empty());
    }
}

/// A client that drops its HTTP/1 connection while the user decides frees
/// the window at once: the prompt is dropped.
#[tokio::test]
async fn an_h1_disconnect_during_confirmation_closes_the_window() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let secret = host.open();
    let mut io = host.connect().await;
    let claimed = claim_with(&mut io, &pair_body(&secret, "Phone")).await;
    assert_eq!(claimed.status, 202);
    let (_, mut answer) = host.next_ask().await;
    let body = wait_body(&secret, &claimed.json()["attempt"]);
    send(&mut io, "POST", "/v1/pair/wait", None, Some(&body)).await;
    // Give the wait time to arrive.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(host.window.status(), WindowStatus::Confirming);
    drop(io);
    tokio::time::timeout(Duration::from_secs(3), answer.closed())
        .await
        .expect("the prompt should be dropped when the client goes away");
    assert_eq!(host.window.status(), WindowStatus::Closed);
    assert_eq!(close_reason(&host), Some(CloseReason::DeviceLeft));
    assert!(host.devices.list().unwrap().is_empty());
}

/// A device that claims but never waits for the answer is dropped after
/// the wait timeout, like one that disconnected: the prompt goes away and
/// the window closes as left. Its late wait hears `timed_out`.
#[tokio::test]
async fn a_claim_whose_wait_never_comes_times_out() {
    let host = start(Setup {
        pairing: PairingConfig {
            wait_timeout: Duration::from_millis(300),
            ..PairingConfig::default()
        },
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let secret = host.open();
    let mut io = host.connect().await;
    let claimed = claim_with(&mut io, &pair_body(&secret, "Phone")).await;
    assert_eq!(claimed.status, 202);
    let (_, mut answer) = host.next_ask().await;
    tokio::time::timeout(Duration::from_secs(3), answer.closed())
        .await
        .expect("the prompt should be dropped at the wait timeout");
    assert_eq!(close_reason(&host), Some(CloseReason::DeviceLeft));
    let reply = wait_on(&mut host.connect().await, &secret, &claimed).await;
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert_eq!(reply.json()["reason"], "timed_out");
    assert!(host.devices.list().unwrap().is_empty());
}

/// An approval that comes before the device waits is kept for its wait.
#[tokio::test]
async fn an_answer_before_the_wait_is_kept_for_it() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let secret = host.open();
    let mut io = host.connect().await;
    let claimed = claim_with(&mut io, &pair_body(&secret, "Phone")).await;
    host.next_ask().await.1.send(true).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Approved, not yet stored: the window stays busy until the wait.
    assert_eq!(host.window.status(), WindowStatus::Confirming);
    let reply = wait_on(&mut io, &secret, &claimed).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(close_reason(&host), Some(CloseReason::Paired));
}

/// The same with an HTTP/2 stream reset.
#[tokio::test]
async fn an_h2_reset_during_confirmation_closes_the_window() {
    let host = start(Setup {
        approve_all: false,
        ..Setup::default()
    })
    .await;
    let secret = host.open();
    let tls = host.connect_with(&[b"h2"]).await.unwrap();
    let (mut sender, connection) = hyper::client::conn::http2::handshake(
        hyper_util::rt::TokioExecutor::new(),
        hyper_util::rt::TokioIo::new(tls),
    )
    .await
    .unwrap();
    tokio::spawn(connection);
    let claim = Request::post("https://spiral-host/v1/pair")
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(axum::body::Bytes::from(
            pair_body(&secret, "Phone"),
        )))
        .unwrap();
    let claimed = sender.send_request(claim).await.unwrap();
    assert_eq!(claimed.status(), 202);
    let claimed: Value = serde_json::from_slice(
        &http_body_util::BodyExt::collect(claimed.into_body())
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    let request = Request::post("https://spiral-host/v1/pair/wait")
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(axum::body::Bytes::from(
            wait_body(&secret, &claimed["attempt"]),
        )))
        .unwrap();
    let pending = tokio::spawn(async move { sender.send_request(request).await.map(|_| ()) });
    let (_, mut answer) = host.next_ask().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    pending.abort();
    tokio::time::timeout(Duration::from_secs(3), answer.closed())
        .await
        .expect("the prompt should be dropped when the stream is reset");
    assert_eq!(host.window.status(), WindowStatus::Closed);
}

/// A slow pair body on an untrusted connection gets the untrusted lifetime,
/// not the pair route's long timeout.
#[tokio::test]
async fn a_slow_pair_body_is_cut_at_the_untrusted_timeout() {
    let host = start(Setup {
        serve: ServeConfig {
            untrusted_timeout: Duration::from_millis(300),
            ..ServeConfig::default()
        },
        ..Setup::default()
    })
    .await;
    let _secret = host.open();
    let mut io = host.connect().await;
    io.write_all(
        b"POST /v1/pair HTTP/1.1\r\nHost: spiral\r\nContent-Type: application/json\r\n\
          Content-Length: 4000\r\n\r\n{\"secret\":",
    )
    .await
    .unwrap();
    let mut rest = Vec::new();
    let closed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            // A byte now and then, as a slowloris would.
            if io.write_all(b" ").await.is_err() {
                return;
            }
            tokio::select! {
                read = io.read_to_end(&mut rest) => { let _ = read; return; }
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "the untrusted connection should be closed");
}

/// A paired device's connection that sends a wrong secret keeps its trust
/// and stays open.
#[tokio::test]
async fn a_wrong_secret_on_a_trusted_connection_changes_nothing() {
    let host = start(Setup::default()).await;
    let secret = host.open();
    let mut io = host.connect().await;
    let paired: PairResponse =
        serde_json::from_str(&pair_on(&mut io, &secret, "Phone").await.body).unwrap();
    let _reopened = host.open();
    let reply = pair_on(&mut io, &random_secret(), "Phone").await;
    assert_eq!(reply.status, 401);
    assert!(!reply.closes(), "{}", reply.head);
    assert_eq!(sync_state(&mut io, &paired.token).await, 200);
}

/// The database, its journal and its lock file stay private while
/// written, and a symlinked database is refused.
#[cfg(unix)]
#[test]
fn devices_db_files_stay_private() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("host");
    let store = DeviceStore::open(&dir).unwrap();
    // Hold a write transaction open from another connection so the journal
    // exists while we look.
    let other = rusqlite::Connection::open(dir.join(DEVICES_FILE)).unwrap();
    other
        .execute_batch("BEGIN IMMEDIATE; DELETE FROM devices;")
        .unwrap();
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    for suffix in ["-journal", ".lock"] {
        assert!(
            names.iter().any(|p| p.to_string_lossy().ends_with(suffix)),
            "{suffix}: {names:?}"
        );
    }
    for path in &names {
        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{}", path.display());
    }
    other.execute_batch("ROLLBACK").unwrap();
    drop(store);

    let linked = root.path().join("linked");
    std::fs::create_dir(&linked).unwrap();
    std::fs::set_permissions(&linked, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(dir.join(DEVICES_FILE), linked.join(DEVICES_FILE)).unwrap();
    assert!(DeviceStore::open(&linked).is_err());
}

/// Records the check code the host asks with, and approves.
#[derive(Clone, Default)]
struct RecordCode(Arc<std::sync::Mutex<Vec<String>>>);

impl PairingConfirm for RecordCode {
    fn confirm<'a>(&'a self, _device_name: &'a str, check_code: &'a str) -> ConfirmFuture<'a> {
        self.0.lock().unwrap().push(check_code.to_string());
        Box::pin(std::future::ready(true))
    }
}

/// The host asks with the code of the secret, the device's nonce and the
/// host's nonce from the claim's answer: the code the device works out and
/// shows.
#[tokio::test]
async fn the_host_asks_with_the_devices_check_code() {
    let window = Arc::new(PairingWindow::default());
    let codes = RecordCode::default();
    let (app, _dir) = bare_app(Arc::clone(&window), codes.clone());
    let secret = window.open().unwrap().secret;
    let (status, claimed) = claim_bare(&app, &secret, "Phone").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let claimed: PairClaimResponse = serde_json::from_value(claimed).unwrap();
    let expected = pairing_check_code(
        &secret,
        &PairingNonce::from_bytes(NONCE),
        &claimed.host_nonce,
    );
    let body =
        serde_json::to_string(&json!({ "secret": secret, "attempt": claimed.attempt })).unwrap();
    assert_eq!(call(&app, post_wait(body)).await, StatusCode::OK);
    assert_eq!(*codes.0.lock().unwrap(), std::slice::from_ref(&expected));
    assert_eq!(expected.len(), 4);
    assert!(expected.bytes().all(|b| b.is_ascii_digit()));
}

/// M1(b): grinding. Someone with the secret who saw the code on the user's
/// phone, and can drop the phone's claim, used to search offline for a
/// nonce of their own that gives that code. Now the code also hangs on a
/// host nonce drawn after the claim commits to its nonce, so the best such
/// a search can do is guess the host's nonce. Here it guesses all zeros,
/// finds a device nonce that would match, and still gets the code of the
/// nonce the host picked, which it can't steer.
#[tokio::test]
async fn grinding_a_device_nonce_no_longer_picks_the_code() {
    let window = Arc::new(PairingWindow::default());
    let codes = RecordCode::default();
    let (app, _dir) = bare_app(Arc::clone(&window), codes.clone());
    let seen_on_phone = "1234";
    let guess = PairingNonce::from_bytes([0; 32]);
    let mut matched = 0;
    for round in 0..3u8 {
        let secret = window.open().unwrap().secret;
        // The offline search: about 10 000 hashes.
        let ground = (0u32..)
            .map(|n| {
                let mut bytes = [round; 32];
                bytes[..4].copy_from_slice(&n.to_be_bytes());
                PairingNonce::from_bytes(bytes)
            })
            .find(|nonce| pairing_check_code(&secret, nonce, &guess) == seen_on_phone)
            .unwrap();
        let body = json!({ "secret": secret, "device_name": "Phone", "nonce": ground }).to_string();
        let (status, claimed) = call_json(&app, post_pair("application/json", body)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let claimed: PairClaimResponse = serde_json::from_value(claimed).unwrap();
        assert_ne!(claimed.host_nonce, guess);
        // The prompt goes up in a task of its own, straight after the claim.
        let shown = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(code) = codes.0.lock().unwrap().get(usize::from(round)) {
                    return code.clone();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the host should have asked");
        assert_eq!(
            shown,
            pairing_check_code(&secret, &ground, &claimed.host_nonce)
        );
        matched += usize::from(shown == seen_on_phone);
        window.close();
    }
    // Each round matches by chance 1 time in 10 000.
    assert!(matched < 3, "the ground nonce picked the code every time");
}
