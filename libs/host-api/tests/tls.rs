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
    router, serve_tls, ConnectionTrust, DevTokenAuth, HostApi, HostFuture, HostIdentity,
    HostLibrary, HostLibraryError, ServeConfig,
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
    let tls = identity.server_config().unwrap();
    let task = tokio::spawn(async move {
        serve_tls(listener, tls, app, config, async {
            let _ = stopped.await;
        })
        .await
        .unwrap()
    });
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

/// Sends one keep-alive HTTP/1.1 request.
async fn send(io: &mut (impl AsyncWriteExt + Unpin), path: &str, token: Option<&str>) {
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    io.write_all(format!("GET {path} HTTP/1.1\r\nHost: spiral\r\n{auth}\r\n").as_bytes())
        .await
        .unwrap();
}

/// Reads one HTTP/1.1 response with a Content-Length body: its status
/// line, or `None` if the connection closed first.
async fn read_response(io: &mut (impl AsyncRead + Unpin)) -> Option<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match io.read(&mut byte).await {
            Ok(1) => head.push(byte[0]),
            _ => return None,
        }
    }
    let head = String::from_utf8(head).unwrap();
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
    Some(status_line(&head).to_string())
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

/// A server holding the pinned certificate but not its key can't pass as
/// the host: the pin covers the key, and the handshake signature proves it.
/// (Also proves the test verifier checks that signature, so the other tests
/// aren't passing on the pin alone.)
#[tokio::test]
async fn a_copy_of_the_certificate_without_the_key_is_refused() {
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use rustls::server::{ClientHello, ResolvesServerCert};
    use rustls::sign::CertifiedKey;

    #[derive(Debug)]
    struct Impostor(Arc<CertifiedKey>);
    impl ResolvesServerCert for Impostor {
        fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
            Some(self.0.clone())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let host = HostIdentity::load_or_create(dir.path()).unwrap();
    let other = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let other_key = rustls::crypto::ring::sign::any_ecdsa_type(&PrivateKeyDer::Pkcs8(
        PrivatePkcs8KeyDer::from(other.serialize_der()),
    ))
    .unwrap();
    let stolen = CertifiedKey::new(vec![host.certificate_der().clone()], other_key);
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .with_no_client_auth()
    .with_cert_resolver(Arc::new(Impostor(Arc::new(stolen))));
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let _ = acceptor.accept(tcp).await;
    });

    let err = connect_with(addr, host.spki_sha256(), &[b"http/1.1"])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("BadSignature"), "{err}");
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
async fn a_newcomer_evicts_the_oldest_untrusted_connection() {
    let server = start(
        api(),
        ServeConfig {
            max_connections: 2,
            max_untrusted_connections: 2,
            ..ServeConfig::default()
        },
    )
    .await;

    // Two peers take both slots by never finishing their handshakes.
    let mut first = TcpStream::connect(server.addr).await.unwrap();
    let _second = TcpStream::connect(server.addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    // A third still gets in, and the oldest staller is closed for it.
    let response = request(connect(&server).await.unwrap(), "/v1/sync/state", None).await;
    assert_eq!(status_line(&response), "HTTP/1.1 401 Unauthorized");
    let waited = time_until_closed(&mut first, Duration::from_secs(2)).await;
    assert!(waited < Duration::from_secs(1), "{waited:?}");

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn trusted_connections_are_never_evicted() {
    let server = start(
        api(),
        ServeConfig {
            max_connections: 2,
            ..ServeConfig::default()
        },
    )
    .await;
    let mut trusted = Vec::new();
    for _ in 0..2 {
        let mut io = connect(&server).await.unwrap();
        send(&mut io, "/v1/sync/state", Some(TOKEN)).await;
        assert_eq!(read_response(&mut io).await.unwrap(), "HTTP/1.1 200 OK");
        trusted.push(io);
    }

    // Every slot is trusted, so a newcomer is closed at once.
    let mut newcomer = TcpStream::connect(server.addr).await.unwrap();
    let waited = time_until_closed(&mut newcomer, Duration::from_secs(2)).await;
    assert!(waited < Duration::from_secs(1), "{waited:?}");
    for io in &mut trusted {
        send(io, "/v1/sync/state", Some(TOKEN)).await;
        assert_eq!(read_response(io).await.unwrap(), "HTTP/1.1 200 OK");
    }

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn an_untrusted_connection_is_closed_but_a_trusted_one_stays() {
    let untrusted_timeout = Duration::from_millis(300);
    let server = start(
        api(),
        ServeConfig {
            untrusted_timeout,
            ..ServeConfig::default()
        },
    )
    .await;

    let mut untrusted = connect(&server).await.unwrap();
    let mut trusted = connect(&server).await.unwrap();
    let started = Instant::now();
    send(&mut untrusted, "/v1/sync/state", None).await;
    assert_eq!(
        read_response(&mut untrusted).await.unwrap(),
        "HTTP/1.1 401 Unauthorized"
    );
    send(&mut trusted, "/v1/sync/state", Some(TOKEN)).await;
    assert_eq!(
        read_response(&mut trusted).await.unwrap(),
        "HTTP/1.1 200 OK"
    );

    time_until_closed(&mut untrusted, Duration::from_secs(2)).await;
    assert!(started.elapsed() >= untrusted_timeout / 2);
    tokio::time::sleep(untrusted_timeout).await;
    send(&mut trusted, "/v1/sync/state", Some(TOKEN)).await;
    assert_eq!(
        read_response(&mut trusted).await.unwrap(),
        "HTTP/1.1 200 OK"
    );

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

/// A route that checks a credential of its own (as pairing will) marks its
/// connection trusted, so a long wait isn't cut off as untrusted.
#[tokio::test]
async fn a_route_can_mark_its_connection_trusted() {
    let untrusted_timeout = Duration::from_millis(300);
    let wait = move || tokio::time::sleep(untrusted_timeout * 2);
    let app = Router::new()
        .route(
            "/pair",
            get(
                move |axum::Extension(trust): axum::Extension<ConnectionTrust>| async move {
                    trust.mark_trusted();
                    wait().await;
                    "paired"
                },
            ),
        )
        .route(
            "/wait",
            get(move || async move {
                wait().await;
                "waited"
            }),
        );
    let server = start(
        app,
        ServeConfig {
            untrusted_timeout,
            ..ServeConfig::default()
        },
    )
    .await;

    let response = request(connect(&server).await.unwrap(), "/pair", None).await;
    assert!(response.ends_with("paired"), "{response}");
    let response = request(connect(&server).await.unwrap(), "/wait", None).await;
    assert_eq!(response, "", "an untrusted connection is closed mid-wait");

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

#[tokio::test]
async fn a_busy_http1_connection_is_not_closed_as_idle() {
    let idle_timeout = Duration::from_millis(300);
    let server = start(
        api(),
        ServeConfig {
            idle_timeout,
            ..ServeConfig::default()
        },
    )
    .await;
    let mut io = connect(&server).await.unwrap();
    let started = Instant::now();
    while started.elapsed() < idle_timeout * 4 {
        send(&mut io, "/v1/sync/state", Some(TOKEN)).await;
        assert_eq!(
            read_response(&mut io).await.as_deref(),
            Some("HTTP/1.1 200 OK"),
            "closed after {:?}",
            started.elapsed()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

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
            // Shorter than the body's gaps: time spent producing the next
            // chunk is not the peer's stall.
            write_stall_timeout: AUDIO_GAP * 4 / 5,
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

struct ScriptedServer {
    incoming: mpsc::UnboundedSender<(tokio::io::DuplexStream, SocketAddr)>,
    pin: [u8; 32],
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

fn start_scripted(config: ServeConfig) -> ScriptedServer {
    let identity_dir = tempfile::tempdir().unwrap();
    let identity = HostIdentity::load_or_create(identity_dir.path()).unwrap();
    let (incoming, accepted) = mpsc::unbounded_channel();
    let (stop, stopped) = oneshot::channel::<()>();
    let tls = identity.server_config().unwrap();
    let task = tokio::spawn(async move {
        serve_tls(
            ScriptedListener { incoming: accepted },
            tls,
            api(),
            config,
            async {
                let _ = stopped.await;
            },
        )
        .await
        .unwrap()
    });
    ScriptedServer {
        incoming,
        pin: identity.spki_sha256(),
        stop,
        task,
    }
}

impl ScriptedServer {
    /// A TLS session over a new stream from `ip`.
    async fn connect(
        &self,
        ip: &str,
        alpn: &[&[u8]],
        buffer: usize,
    ) -> std::io::Result<TlsStream<tokio::io::DuplexStream>> {
        let io = dial_with_buffer(&self.incoming, ip, buffer);
        connector(self.pin, alpn)
            .connect(ServerName::try_from("spiral-host").unwrap(), io)
            .await
    }

    async fn stop(self) {
        self.stop.send(()).unwrap();
        self.task.await.unwrap();
    }
}

fn dial_with_buffer(
    incoming: &mpsc::UnboundedSender<(tokio::io::DuplexStream, SocketAddr)>,
    ip: &str,
    buffer: usize,
) -> tokio::io::DuplexStream {
    let (client, host) = tokio::io::duplex(buffer);
    let ip: IpAddr = ip.parse().unwrap();
    incoming.send((host, SocketAddr::new(ip, 50000))).unwrap();
    client
}

/// Whether `io` stays open for `within`, with nothing sent.
async fn stays_open(io: &mut (impl AsyncRead + Unpin), within: Duration) -> bool {
    let mut buf = [0u8; 16];
    tokio::time::timeout(within, io.read(&mut buf))
        .await
        .is_err()
}

#[tokio::test]
async fn a_peer_over_its_limit_loses_only_its_own_oldest_connection() {
    let server = start_scripted(ServeConfig {
        max_untrusted_per_peer: 2,
        ..ServeConfig::default()
    });

    // All stall their handshakes.
    let mut other = dial(&server.incoming, "192.168.1.21");
    // A phone on the same home /64 as the attacker below.
    let mut phone = dial(&server.incoming, "fd00::1");
    let mut first = dial(&server.incoming, "192.168.1.20");
    let mut second = dial(&server.incoming, "192.168.1.20");
    // Same peer, as an IPv4-mapped IPv6 address.
    let mut third = dial(&server.incoming, "::ffff:192.168.1.20");
    let waited = time_until_closed(&mut first, Duration::from_secs(2)).await;
    assert!(waited < Duration::from_secs(1), "{waited:?}");
    let mut v6 = Vec::new();
    for _ in 0..3 {
        v6.push(dial(&server.incoming, "fd00::bad"));
    }
    let waited = time_until_closed(&mut v6[0], Duration::from_secs(2)).await;
    assert!(waited < Duration::from_secs(1), "{waited:?}");
    assert!(stays_open(&mut second, Duration::from_millis(200)).await);
    assert!(stays_open(&mut third, Duration::from_millis(10)).await);
    assert!(stays_open(&mut other, Duration::from_millis(10)).await);
    assert!(stays_open(&mut phone, Duration::from_millis(10)).await);

    server.stop().await;
}

/// The reviewer's lockout: many token-less HTTP/2 connections that never
/// let a response out, from several IPv4 addresses and from rotating
/// addresses in one IPv6 /64. A paired client still gets in.
#[tokio::test]
async fn tokenless_peers_cannot_lock_out_a_paired_client() {
    // Default limits; a short drain so stopping doesn't wait on the stalls.
    let config = ServeConfig {
        drain_timeout: Duration::from_millis(200),
        ..ServeConfig::default()
    };
    let server = start_scripted(config.clone());
    let mut held = Vec::new();
    let mut v6_drivers = Vec::new();
    let peers = (0..6)
        .flat_map(|peer| std::iter::repeat_n(format!("192.168.1.{}", 100 + peer), 8))
        .chain((0..16).map(|n| format!("fd00::{:x}", 0x100 + n)));
    for ip in peers {
        let tls = server.connect(&ip, &[b"h2"], 64 * 1024).await.unwrap();
        let (mut client, connection) = h2::client::Builder::new()
            .initial_window_size(0)
            .handshake::<_, Bytes>(tls)
            .await
            .unwrap();
        let driver = tokio::spawn(connection);
        let request = axum::http::Request::get("https://spiral-host/v1/sync/state")
            .body(())
            .unwrap();
        let (response, _) = client.send_request(request, true).unwrap();
        let response = response.await.unwrap();
        assert_eq!(response.status(), 401);
        if ip.starts_with("fd00") {
            v6_drivers.push(driver);
            held.push((client, response.into_body(), None));
        } else {
            held.push((client, response.into_body(), Some(driver)));
        }
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let alive = held
        .iter()
        .filter_map(|(_, _, driver)| driver.as_ref())
        .chain(&v6_drivers)
        .filter(|driver| !driver.is_finished())
        .count();
    assert!(alive <= config.max_untrusted_connections, "{alive} alive");

    let mut paired = server
        .connect("192.168.1.50", &[b"http/1.1"], 64 * 1024)
        .await
        .unwrap();
    send(&mut paired, "/v1/sync/state", Some(TOKEN)).await;
    assert_eq!(read_response(&mut paired).await.unwrap(), "HTTP/1.1 200 OK");

    server.stop().await;
}

/// A flood of bare TCP connects, which costs the attacker no TLS work, only
/// pushes out other handshakes: a client that finished its handshake still
/// gets to authenticate.
#[tokio::test]
async fn bare_connects_cannot_push_out_a_client_that_finished_its_handshake() {
    let config = ServeConfig {
        max_untrusted_connections: 4,
        ..ServeConfig::default()
    };
    let server = start_scripted(config);
    let mut client = server
        .connect("192.168.1.70", &[b"http/1.1"], 64 * 1024)
        .await
        .unwrap();
    let mut flood = Vec::new();
    for n in 0..32 {
        flood.push(dial(&server.incoming, &format!("192.168.2.{n}")));
    }
    // Every bare connect has been admitted (and the older ones evicted).
    let waited = time_until_closed(&mut flood[0], Duration::from_secs(2)).await;
    assert!(waited < Duration::from_secs(1), "{waited:?}");
    let waited = time_until_closed(&mut flood[27], Duration::from_secs(2)).await;
    assert!(waited < Duration::from_secs(1), "{waited:?}");

    send(&mut client, "/v1/sync/state", Some(TOKEN)).await;
    assert_eq!(read_response(&mut client).await.unwrap(), "HTTP/1.1 200 OK");

    server.stop().await;
}

/// HTTP/2 peers that open a zero window and so never let a response out are
/// dropped once writes stall, with a token or without. The host's own
/// keep-alive pings, which such a peer reads and answers, don't count as
/// progress.
#[tokio::test]
async fn a_zero_window_http2_stream_is_dropped_when_writes_stall() {
    let write_stall_timeout = Duration::from_millis(300);
    let server = start(
        api(),
        ServeConfig {
            write_stall_timeout,
            http2_keep_alive_interval: write_stall_timeout / 6,
            ..ServeConfig::default()
        },
    )
    .await;
    for (token, status) in [(Some(TOKEN), 200), (None, 401)] {
        let tls = connect_with(server.addr, server.pin, &[b"h2"])
            .await
            .unwrap();
        let (mut client, connection) = h2::client::Builder::new()
            .initial_window_size(0)
            .handshake::<_, Bytes>(tls)
            .await
            .unwrap();
        let driver = tokio::spawn(connection);
        let mut request = axum::http::Request::get("https://spiral-host/v1/sync/state");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let (response, _) = client
            .send_request(request.body(()).unwrap(), true)
            .unwrap();
        let response = response.await.unwrap();
        assert_eq!(response.status(), status);
        let _unread = response.into_body();

        let started = Instant::now();
        tokio::time::timeout(Duration::from_secs(3), driver)
            .await
            .expect("the host should drop a connection whose writes stall")
            .unwrap()
            .ok();
        assert!(started.elapsed() >= write_stall_timeout / 2, "{token:?}");
    }

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
}

/// A trusted HTTP/1 peer that pipelines requests and never reads is
/// dropped once the host's writes stall, which frees its slot.
#[tokio::test]
async fn unread_pipelined_http1_responses_free_their_slot() {
    let server = start_scripted(ServeConfig {
        max_connections: 1,
        max_untrusted_connections: 1,
        write_stall_timeout: Duration::from_millis(300),
        ..ServeConfig::default()
    });
    let tls = server
        .connect("192.168.1.60", &[b"http/1.1"], 8 * 1024)
        .await
        .unwrap();
    let (_unread, mut writer) = tokio::io::split(tls);
    let request =
        format!("GET /v1/sync/state HTTP/1.1\r\nHost: h\r\nAuthorization: Bearer {TOKEN}\r\n\r\n")
            .repeat(64);
    let flood =
        tokio::spawn(async move { while writer.write_all(request.as_bytes()).await.is_ok() {} });

    tokio::time::timeout(Duration::from_secs(3), flood)
        .await
        .expect("the host should drop the connection")
        .unwrap();
    let mut next = server
        .connect("192.168.1.61", &[b"http/1.1"], 64 * 1024)
        .await
        .unwrap();
    send(&mut next, "/v1/sync/state", Some(TOKEN)).await;
    assert_eq!(read_response(&mut next).await.unwrap(), "HTTP/1.1 200 OK");

    server.stop().await;
}
