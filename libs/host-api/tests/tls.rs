//! The API served over TLS by `serve_tls`, called by a real TLS client that
//! trusts the host only by its pinned key, as a paired device will.

use axum::body::{Body, Bytes};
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
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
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
        .route(
            "/audio",
            get(|| async {
                Body::new(Ticker {
                    left: AUDIO_CHUNKS,
                    next: Box::pin(tokio::time::sleep(AUDIO_GAP)),
                })
            }),
        )
}

const AUDIO_CHUNKS: usize = 12;
const AUDIO_GAP: Duration = Duration::from_millis(100);
const AUDIO_CHUNK: &[u8] = &[0x55; 1024];

/// A body that trickles out like audio played in real time: a chunk every
/// [`AUDIO_GAP`], [`AUDIO_CHUNKS`] times.
struct Ticker {
    left: usize,
    next: Pin<Box<tokio::time::Sleep>>,
}

impl http_body::Body for Ticker {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Bytes>, Self::Error>>> {
        if self.left == 0 {
            return std::task::Poll::Ready(None);
        }
        std::task::ready!(self.next.as_mut().poll(cx));
        self.left -= 1;
        let deadline = tokio::time::Instant::now() + AUDIO_GAP;
        self.next.as_mut().reset(deadline);
        std::task::Poll::Ready(Some(Ok(http_body::Frame::data(Bytes::from_static(
            AUDIO_CHUNK,
        )))))
    }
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
    connector_for_versions(pin, alpn, rustls::DEFAULT_VERSIONS)
}

fn connector_for_versions(
    pin: [u8; 32],
    alpn: &[&[u8]],
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> TlsConnector {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(versions)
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

/// An HTTP/2 client connection to `server`, and the task driving it, which
/// ends when the host closes the connection.
async fn h2(
    server: &Server,
) -> (
    hyper::client::conn::http2::SendRequest<Body>,
    JoinHandle<hyper::Result<()>>,
) {
    let tls = connect_with(server.addr, server.pin, &[b"h2"])
        .await
        .unwrap();
    let (sender, connection) = hyper::client::conn::http2::handshake(
        hyper_util::rt::TokioExecutor::new(),
        hyper_util::rt::TokioIo::new(tls),
    )
    .await
    .unwrap();
    (sender, tokio::spawn(connection))
}

#[tokio::test]
async fn an_idle_http2_connection_is_closed() {
    let idle_timeout = Duration::from_millis(300);
    let server = start(
        slow_router(),
        ServeConfig {
            idle_timeout,
            ..ServeConfig::default()
        },
    )
    .await;

    // Handshakes, picks h2, and never opens a stream.
    let started = Instant::now();
    let (_sender, connection) = h2(&server).await;
    tokio::time::timeout(Duration::from_secs(5), connection)
        .await
        .expect("the host should close an idle h2 connection")
        .unwrap()
        .unwrap();
    assert!(started.elapsed() >= idle_timeout, "{:?}", started.elapsed());

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn a_streaming_body_keeps_its_http2_connection_open() {
    let idle_timeout = Duration::from_millis(300);
    let server = start(
        slow_router(),
        ServeConfig {
            idle_timeout,
            ..ServeConfig::default()
        },
    )
    .await;
    let (mut sender, connection) = h2(&server).await;

    // The body takes four idle timeouts to arrive, with no other stream.
    let started = Instant::now();
    let response = sender
        .send_request(
            axum::http::Request::get("https://spiral-host/audio")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body = axum::body::to_bytes(Body::new(response.into_body()), usize::MAX)
        .await
        .unwrap();
    assert_eq!(body.len(), AUDIO_CHUNKS * AUDIO_CHUNK.len());
    assert!(
        started.elapsed() > idle_timeout * 3,
        "{:?}",
        started.elapsed()
    );
    assert!(!connection.is_finished());

    // Once the body is done, the connection idles out.
    tokio::time::timeout(Duration::from_secs(5), connection)
        .await
        .expect("the host should close the connection once it idles")
        .unwrap()
        .unwrap();

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn a_tls12_client_is_refused() {
    let server = start(api(), ServeConfig::default()).await;
    let tcp = TcpStream::connect(server.addr).await.unwrap();
    let err = connector_for_versions(server.pin, &[b"http/1.1"], &[&rustls::version::TLS12])
        .connect(ServerName::try_from("spiral-host").unwrap(), tcp)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("ProtocolVersion"), "{err}");

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

/// A listener that hands `serve_tls` in-memory streams with whatever peer
/// address the test says they came from.
struct ScriptedListener {
    incoming: mpsc::UnboundedReceiver<(tokio::io::DuplexStream, SocketAddr)>,
}

impl axum::serve::Listener for ScriptedListener {
    type Io = tokio::io::DuplexStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.incoming.recv().await {
            Some(next) => next,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok("127.0.0.1:0".parse().unwrap())
    }
}

/// Connects to a [`ScriptedListener`] as `ip`: the client end of a new stream.
fn dial(
    incoming: &mpsc::UnboundedSender<(tokio::io::DuplexStream, SocketAddr)>,
    ip: &str,
) -> tokio::io::DuplexStream {
    let (client, host) = tokio::io::duplex(64 * 1024);
    let ip: IpAddr = ip.parse().unwrap();
    incoming.send((host, SocketAddr::new(ip, 50000))).unwrap();
    client
}

#[tokio::test]
async fn one_peer_cannot_take_every_slot() {
    let identity_dir = tempfile::tempdir().unwrap();
    let identity = HostIdentity::load_or_create(identity_dir.path()).unwrap();
    let pin = identity.spki_sha256();
    let (incoming, accepted) = mpsc::unbounded_channel();
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(serve_tls(
        ScriptedListener { incoming: accepted },
        identity.server_config().unwrap(),
        api(),
        ServeConfig {
            max_connections: 10,
            max_connections_per_peer: 2,
            ..ServeConfig::default()
        },
        async {
            let _ = stopped.await;
        },
    ));
    let tls = |io| async move {
        connector(pin, &[b"http/1.1"])
            .connect(ServerName::try_from("spiral-host").unwrap(), io)
            .await
    };

    // One peer stalls two handshakes, then tries a third, as mapped IPv6.
    let first = dial(&incoming, "192.168.1.20");
    let _second = dial(&incoming, "192.168.1.20");
    let mut third = dial(&incoming, "::ffff:192.168.1.20");
    let waited = time_until_closed(&mut third, Duration::from_secs(2)).await;
    assert!(waited < Duration::from_secs(1), "{waited:?}");

    // Another peer is unaffected.
    let mut other = tls(dial(&incoming, "192.168.1.21")).await.unwrap();
    other
        .write_all(b"GET /v1/sync/state HTTP/1.1\r\nHost: spiral\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let response = String::from_utf8(read_until_closed(&mut other).await).unwrap();
    assert_eq!(status_line(&response), "HTTP/1.1 401 Unauthorized");

    // The first peer gets its slot back when one of its connections ends.
    drop(first);
    tokio::time::sleep(Duration::from_millis(100)).await;
    tls(dial(&incoming, "192.168.1.20")).await.unwrap();

    stop.send(()).unwrap();
    task.await.unwrap();
}
