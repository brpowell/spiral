//! The API served over TLS by `serve_tls`, called by a real TLS client that
//! trusts the host only by its pinned key, as a paired device will.

use axum::body::Body;
use axum::routing::get;
use axum::Router;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use spiral_host_api::{
    router, serve_tls, DevTokenAuth, HostApi, HostFuture, HostIdentity, HostLibrary,
    HostLibraryError, ServeConfig,
};
use spiral_sync::{ChangesResponse, HostState, LibraryId, Rev, Snapshot, SyncCursor};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

const TOKEN: &str = "test-token-0123456789";
const LIBRARY_ID: &str = "018d0000-0000-7000-8000-00000000f1f0";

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

fn api() -> Router {
    router(HostApi::new(
        StateOnly,
        DevTokenAuth::new(TOKEN),
        std::env::temp_dir().join("spiral-host-api-unused-cache"),
    ))
}

/// A router whose handlers take their time, for shutdown tests. No auth:
/// these test the connection layer, not the API.
fn slow_router() -> Router {
    Router::new()
        .route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(400)).await;
                "done"
            }),
        )
        .route("/hang", get(std::future::pending::<&'static str>))
}

struct Server {
    addr: SocketAddr,
    pin: [u8; 32],
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

async fn start(app: Router, config: ServeConfig) -> Server {
    let identity_dir = tempfile::tempdir().unwrap();
    let identity = HostIdentity::load_or_create(identity_dir.path()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(serve_tls(
        listener,
        identity.server_config().unwrap(),
        app,
        config,
        async {
            let _ = stopped.await;
        },
    ));
    Server {
        addr,
        pin: identity.spki_sha256(),
        stop,
        task,
    }
}

/// Trusts exactly one key: the SHA-256 of the certificate's
/// SubjectPublicKeyInfo must equal the pin. Names and dates are ignored,
/// signatures are still checked.
#[derive(Debug)]
struct PinnedKey {
    pin: [u8; 32],
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedKey {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let cert = webpki::EndEntityCert::try_from(end_entity)
            .map_err(|_| rustls::Error::InvalidCertificate(CertificateError::BadEncoding))?;
        let spki = cert.subject_public_key_info();
        let hash = ring::digest::digest(&ring::digest::SHA256, spki.as_ref());
        if hash.as_ref() == self.pin {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn connector(pin: [u8; 32], alpn: &[&[u8]]) -> TlsConnector {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedKey { pin, provider }))
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    TlsConnector::from(Arc::new(config))
}

async fn connect_with(
    addr: SocketAddr,
    pin: [u8; 32],
    alpn: &[&[u8]],
) -> std::io::Result<TlsStream<TcpStream>> {
    let tcp = TcpStream::connect(addr).await?;
    let name = ServerName::try_from("spiral-host").unwrap();
    connector(pin, alpn).connect(name, tcp).await
}

async fn connect(server: &Server) -> std::io::Result<TlsStream<TcpStream>> {
    connect_with(server.addr, server.pin, &[b"http/1.1"]).await
}

/// One HTTP/1.1 request with `Connection: close`; the whole response.
async fn request(mut io: TlsStream<TcpStream>, path: &str, authorization: Option<&str>) -> String {
    let auth = authorization
        .map(|value| format!("Authorization: {value}\r\n"))
        .unwrap_or_default();
    io.write_all(
        format!("GET {path} HTTP/1.1\r\nHost: spiral\r\nConnection: close\r\n{auth}\r\n")
            .as_bytes(),
    )
    .await
    .unwrap();
    let response = read_until_closed(&mut io).await;
    String::from_utf8(response).unwrap()
}

/// Everything the peer sends until it closes. A close without TLS
/// close_notify counts as closed.
async fn read_until_closed(io: &mut (impl AsyncRead + Unpin)) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match io.read(&mut buf).await {
            Ok(0) | Err(_) => return out,
            Ok(n) => out.extend_from_slice(&buf[..n]),
        }
    }
}

/// How long until the peer closes `io`, sending nothing first.
async fn time_until_closed(io: &mut (impl AsyncRead + Unpin), within: Duration) -> Duration {
    let started = Instant::now();
    let read = tokio::time::timeout(within, read_until_closed(io))
        .await
        .expect("the host should have closed the connection");
    assert!(read.is_empty(), "{}", String::from_utf8_lossy(&read));
    started.elapsed()
}

fn status_line(response: &str) -> &str {
    response.lines().next().unwrap_or("")
}

#[tokio::test]
async fn a_pinned_client_connects_and_still_needs_a_token() {
    let server = start(api(), ServeConfig::default()).await;

    for authorization in [
        None,
        Some("Bearer wrong"),
        Some(&format!("Basic {TOKEN}") as &str),
    ] {
        let response = request(
            connect(&server).await.unwrap(),
            "/v1/sync/state",
            authorization,
        )
        .await;
        assert_eq!(
            status_line(&response),
            "HTTP/1.1 401 Unauthorized",
            "{authorization:?}"
        );
        let head = response.split("\r\n\r\n").next().unwrap();
        assert!(
            head.lines()
                .any(|line| line.eq_ignore_ascii_case("www-authenticate: Bearer")),
            "{response}"
        );
        assert!(
            response.ends_with(r#"{"error":"unauthorized"}"#),
            "{response}"
        );
    }
    // Loopback is not trusted for anything: unknown paths are 401 too.
    let response = request(connect(&server).await.unwrap(), "/nope", None).await;
    assert_eq!(status_line(&response), "HTTP/1.1 401 Unauthorized");

    let response = request(
        connect(&server).await.unwrap(),
        "/v1/sync/state",
        Some(&format!("Bearer {TOKEN}")),
    )
    .await;
    assert_eq!(status_line(&response), "HTTP/1.1 200 OK");
    assert!(response.contains(LIBRARY_ID), "{response}");

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn http2_is_picked_by_alpn() {
    let server = start(api(), ServeConfig::default()).await;
    let tls = connect_with(server.addr, server.pin, &[b"h2", b"http/1.1"])
        .await
        .unwrap();
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));

    let (mut sender, connection) = hyper::client::conn::http2::handshake(
        hyper_util::rt::TokioExecutor::new(),
        hyper_util::rt::TokioIo::new(tls),
    )
    .await
    .unwrap();
    tokio::spawn(connection);
    for (authorization, expected) in [(None, 401), (Some(format!("Bearer {TOKEN}")), 200)] {
        let mut request = axum::http::Request::get("https://spiral-host/v1/sync/state");
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        let response = sender
            .send_request(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn a_client_pinning_another_key_never_gets_a_session() {
    let server = start(api(), ServeConfig::default()).await;
    let mut wrong = server.pin;
    wrong[0] ^= 1;
    let err = connect_with(server.addr, wrong, &[b"http/1.1"])
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("ApplicationVerificationFailure"),
        "{err}"
    );

    // The host is fine; the right pin still works.
    let response = request(connect(&server).await.unwrap(), "/v1/sync/state", None).await;
    assert_eq!(status_line(&response), "HTTP/1.1 401 Unauthorized");

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn a_stalled_handshake_is_dropped_without_blocking_anyone() {
    let handshake_timeout = Duration::from_secs(2);
    let server = start(
        api(),
        ServeConfig {
            handshake_timeout,
            ..ServeConfig::default()
        },
    )
    .await;

    // Connects, then never says a word.
    let mut stalled = TcpStream::connect(server.addr).await.unwrap();

    // Others are served meanwhile, well inside the stalled peer's timeout.
    let started = Instant::now();
    for _ in 0..3 {
        let response = request(connect(&server).await.unwrap(), "/v1/sync/state", None).await;
        assert_eq!(status_line(&response), "HTTP/1.1 401 Unauthorized");
    }
    assert!(
        started.elapsed() < handshake_timeout,
        "{:?}",
        started.elapsed()
    );

    let waited = time_until_closed(&mut stalled, Duration::from_secs(5)).await;
    assert!(
        waited + started.elapsed() >= handshake_timeout,
        "{waited:?}"
    );

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn connections_over_the_cap_are_closed_at_once() {
    let server = start(
        api(),
        ServeConfig {
            max_connections: 2,
            ..ServeConfig::default()
        },
    )
    .await;

    // Two peers hold both slots by never finishing their handshakes.
    let first = TcpStream::connect(server.addr).await.unwrap();
    let _second = TcpStream::connect(server.addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut third = TcpStream::connect(server.addr).await.unwrap();
    let waited = time_until_closed(&mut third, Duration::from_secs(2)).await;
    assert!(waited < Duration::from_secs(1), "{waited:?}");
    assert!(connect(&server).await.is_err());

    // A slot frees as soon as its connection ends.
    drop(first);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let response = request(connect(&server).await.unwrap(), "/v1/sync/state", None).await;
    assert_eq!(status_line(&response), "HTTP/1.1 401 Unauthorized");

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn an_http1_connection_that_sends_no_request_is_closed() {
    let header_read_timeout = Duration::from_millis(300);
    let server = start(
        api(),
        ServeConfig {
            header_read_timeout,
            ..ServeConfig::default()
        },
    )
    .await;

    let mut idle = connect(&server).await.unwrap();
    let waited = time_until_closed(&mut idle, Duration::from_secs(5)).await;
    assert!(waited >= header_read_timeout / 2, "{waited:?}");

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn shutdown_stops_accepting_and_lets_requests_finish() {
    let server = start(
        slow_router(),
        ServeConfig {
            drain_timeout: Duration::from_secs(5),
            ..ServeConfig::default()
        },
    )
    .await;

    let mut idle = connect(&server).await.unwrap();
    let in_flight = tokio::spawn(request(connect(&server).await.unwrap(), "/slow", None));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let started = Instant::now();
    server.stop.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        TcpStream::connect(server.addr).await.is_err(),
        "no new connections once shutdown starts"
    );

    let response = in_flight.await.unwrap();
    assert_eq!(status_line(&response), "HTTP/1.1 200 OK");
    assert!(response.ends_with("done"), "{response}");
    // The idle connection is closed without waiting out the drain timeout.
    time_until_closed(&mut idle, Duration::from_secs(2)).await;
    server.task.await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn shutdown_closes_what_is_left_after_the_drain_timeout() {
    let drain_timeout = Duration::from_millis(300);
    let server = start(
        slow_router(),
        ServeConfig {
            drain_timeout,
            ..ServeConfig::default()
        },
    )
    .await;

    let stuck = tokio::spawn(request(connect(&server).await.unwrap(), "/hang", None));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let started = Instant::now();
    server.stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), server.task)
        .await
        .expect("serve_tls should return after the drain timeout")
        .unwrap();
    let elapsed = started.elapsed();
    assert!(elapsed >= drain_timeout, "{elapsed:?}");

    // The hung request's connection was closed with no response.
    let response = tokio::time::timeout(Duration::from_secs(2), stuck)
        .await
        .expect("the connection should be closed")
        .unwrap();
    assert_eq!(response, "");
}
