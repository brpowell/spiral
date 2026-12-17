//! The live channel over TLS, as the iOS app opens it: a device is connected
//! while its WebSocket is open, and gone when it closes. Dead peers are in
//! `live`'s own tests, where the clock can be paused.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::ServerName;
use spiral_host_api::{
    router, serve_tls, ApproveEveryDevice, CustomizationFile, CustomizationSource, DeviceAuth,
    DevicePresence, DeviceStore, HostApi, HostFuture, HostIdentity, HostLibrary, HostLibraryError,
    IssuedDevice, Pairing, PairingWindow, ServeConfig,
};
use spiral_sync::{
    Capabilities, ChangesResponse, CustomizationResponse, CustomizationRevision, DeviceInstallId,
    FileHash, HostState, LibraryId, PlanEdit, Rev, Snapshot, SyncCursor,
};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::WebSocketStream;
use tower::ServiceExt;

mod common;

const PATH: &str = "/v1/devices/self/live";
/// Well inside the idle window, so a device gone by then left at once.
const SOON: Duration = Duration::from_secs(5);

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

/// Customization that only ever moves its revision on.
struct Revisions(Arc<watch::Sender<CustomizationRevision>>);

impl CustomizationSource for Revisions {
    fn customization<'a>(
        &'a self,
        _capabilities: &'a Capabilities,
    ) -> HostFuture<'a, CustomizationResponse> {
        Box::pin(async { Err(HostLibraryError::Unsupported) })
    }

    fn revisions(&self) -> watch::Receiver<CustomizationRevision> {
        self.0.subscribe()
    }

    fn file<'a>(&'a self, _sha256: &'a FileHash) -> HostFuture<'a, Option<CustomizationFile>> {
        Box::pin(async { Ok(None) })
    }
}

struct Host {
    _dir: TempDir,
    revisions: Arc<watch::Sender<CustomizationRevision>>,
    devices: Arc<DeviceStore>,
    app: Router,
    addr: SocketAddr,
    pin: [u8; 32],
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Host {
    async fn start(config: ServeConfig) -> Host {
        let dir = tempfile::tempdir().unwrap();
        let devices = Arc::new(DeviceStore::open(&dir.path().join("host")).unwrap());
        let identity = HostIdentity::load_or_create(&dir.path().join("host")).unwrap();
        let revisions = Arc::new(watch::Sender::new(CustomizationRevision(1)));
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
            ))
            .with_customization(Revisions(Arc::clone(&revisions))),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let tls = identity.server_config().unwrap();
        let served = app.clone();
        let task = tokio::spawn(async move {
            serve_tls(listener, tls, served, config, async {
                let _ = stopped.await;
            })
            .await
            .unwrap()
        });
        Host {
            _dir: dir,
            revisions,
            devices,
            app,
            addr,
            pin: identity.spki_sha256(),
            stop: Some(stop),
            task,
        }
    }

    fn presence(&self) -> &DevicePresence {
        self.devices.presence()
    }

    /// Opens the live channel with `token`.
    async fn open(&self, token: &str) -> Result<WebSocketStream<TlsStream<TcpStream>>, Error> {
        let tcp = TcpStream::connect(self.addr).await.unwrap();
        let tls = common::connector(self.pin, &[b"http/1.1"])
            .connect(ServerName::try_from("127.0.0.1").unwrap(), tcp)
            .await
            .map_err(Error::Io)?;
        let mut request = format!("wss://{}{PATH}", self.addr)
            .into_client_request()
            .unwrap();
        let value = format!("Bearer {token}").parse().unwrap();
        request.headers_mut().insert("authorization", value);
        Ok(tokio_tungstenite::client_async(request, tls).await?.0)
    }

    /// Waits until exactly these devices are connected.
    async fn until(&self, devices: &[&IssuedDevice]) {
        let ids = devices.iter().map(|d| d.device.id.clone()).collect();
        let mut changes = self.presence().subscribe();
        tokio::time::timeout(SOON, changes.wait_for(|connected| *connected == ids))
            .await
            .unwrap_or_else(|_| panic!("still {:?}, not {ids:?}", self.presence().connected()))
            .unwrap();
    }
}

async fn close_code(socket: &mut WebSocketStream<TlsStream<TcpStream>>) -> u16 {
    tokio::time::timeout(SOON, async {
        loop {
            if let Message::Close(Some(frame)) = socket.next().await.unwrap().unwrap() {
                return frame.code.into();
            }
        }
    })
    .await
    .expect("a close frame")
}

fn refusal(result: Result<WebSocketStream<TlsStream<TcpStream>>, Error>) -> u16 {
    match result {
        Err(Error::Http(response)) => response.status().as_u16(),
        Err(e) => panic!("no answer: {e}"),
        Ok(_) => panic!("it opened"),
    }
}

#[tokio::test]
async fn a_device_is_connected_while_its_channel_is_open() {
    let host = Host::start(ServeConfig {
        // The channel outlives the limits on quiet and untrusted connections.
        idle_timeout: Duration::from_millis(100),
        untrusted_timeout: Duration::from_millis(100),
        header_read_timeout: Duration::from_millis(100),
        write_stall_timeout: Duration::from_millis(100),
        ..ServeConfig::default()
    })
    .await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let mut socket = host.open(&phone.token).await.unwrap();
    host.until(&[&phone]).await;

    let hello = r#"{"v":1,"type":"subscribe","types":[]}"#;
    socket.send(Message::text(hello)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    socket.send(Message::Ping("hi".into())).await.unwrap();
    let pong = tokio::time::timeout(SOON, socket.next()).await.unwrap();
    assert_eq!(pong.unwrap().unwrap(), Message::Pong("hi".into()));
    host.until(&[&phone]).await;

    // It leaves when it says so, and comes back when it calls again.
    socket.close(None).await.unwrap();
    host.until(&[]).await;
    let socket = host.open(&phone.token).await.unwrap();
    host.until(&[&phone]).await;
    // An app that is killed says nothing, but its connection goes.
    drop(socket);
    host.until(&[]).await;
}

#[tokio::test]
async fn only_a_paired_device_gets_a_channel() {
    let host = Host::start(ServeConfig::default()).await;
    assert_eq!(refusal(host.open("not-a-token").await), 401);
    assert!(host.presence().connected().is_empty());

    // A plain request isn't an upgrade.
    let phone = host.devices.issue("Phone", None).unwrap();
    let request = Request::get(PATH)
        .header("authorization", format!("Bearer {}", phone.token))
        .body(Body::empty())
        .unwrap();
    let response = host.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn revoking_a_device_closes_its_channel() {
    let host = Host::start(ServeConfig::default()).await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let tablet = host.devices.issue("Tablet", None).unwrap();
    let mut socket = host.open(&phone.token).await.unwrap();
    let _tablet_socket = host.open(&tablet.token).await.unwrap();
    host.until(&[&phone, &tablet]).await;

    assert!(host.devices.revoke(&phone.device.id).unwrap());
    assert_eq!(close_code(&mut socket).await, 1008);
    host.until(&[&tablet]).await;
    assert_eq!(refusal(host.open(&phone.token).await), 401);
}

#[tokio::test]
async fn pairing_again_closes_the_old_tokens_channel() {
    let host = Host::start(ServeConfig::default()).await;
    let install: DeviceInstallId =
        serde_json::from_str("\"0198c0de-0000-7000-8000-000000000001\"").unwrap();
    let phone = host.devices.issue("Phone", Some(&install)).unwrap();
    let mut socket = host.open(&phone.token).await.unwrap();
    host.until(&[&phone]).await;
    let again = host.devices.issue("Phone", Some(&install)).unwrap();
    assert_eq!(again.device.id, phone.device.id);
    assert_eq!(close_code(&mut socket).await, 1008);
    let _socket = host.open(&again.token).await.unwrap();
    host.until(&[&again]).await;
}

#[tokio::test]
async fn a_stopping_host_closes_channels() {
    let mut host = Host::start(ServeConfig::default()).await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let mut socket = host.open(&phone.token).await.unwrap();
    host.until(&[&phone]).await;
    host.stop.take().unwrap().send(()).unwrap();
    assert_eq!(close_code(&mut socket).await, 1001);
    host.until(&[]).await;
    tokio::time::timeout(SOON, host.task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn an_open_channel_keeps_its_connection_slot() {
    let host = Host::start(ServeConfig {
        max_trusted_per_device: 1,
        ..ServeConfig::default()
    })
    .await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let mut socket = host.open(&phone.token).await.unwrap();
    assert_eq!(refusal(host.open(&phone.token).await), 503);
    socket.close(None).await.unwrap();
    drop(socket);
    // The slot is free again once the host sees the connection close.
    tokio::time::timeout(SOON, async {
        while host.open(&phone.token).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_device_says_how_far_its_sync_is() {
    let host = Host::start(ServeConfig::default()).await;
    let phone = host.devices.issue("iPhone", None).unwrap();
    let mut socket = host.open(&phone.token).await.unwrap();
    let mut changes = host.devices.sync_progress().subscribe();
    let report = Message::Text(r#"{"v":1,"type":"sync","percent":42}"#.into());
    socket.send(report).await.unwrap();
    let id = phone.device.id.as_str();
    tokio::time::timeout(SOON, changes.wait_for(|syncing| syncing.contains_key(id)))
        .await
        .expect("the report")
        .unwrap();
    assert_eq!(host.devices.sync_progress().syncing()[id], 42);
}

#[tokio::test]
async fn a_device_hears_of_the_hosts_edits_but_not_its_own() {
    let host = Host::start(ServeConfig::default()).await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let mut socket = host.open(&phone.token).await.unwrap();
    let hello = r#"{"v":1,"type":"subscribe","types":["plan_changed"]}"#;
    socket.send(Message::text(hello)).await.unwrap();

    let pin = |id: &str| {
        [PlanEdit::Pin {
            track_ids: vec![id.into()],
            at_ms: 1,
        }]
    };
    let id = &phone.device.id;
    host.devices.edit_download_plan(id, &pin("a"), 1).unwrap();
    let quiet = tokio::time::timeout(Duration::from_millis(300), socket.next()).await;
    assert!(quiet.is_err(), "its own edit");
    host.devices
        .edit_download_plan_as_host(id, &pin("b"))
        .unwrap();
    let heard = tokio::time::timeout(SOON, socket.next()).await.unwrap();
    let text = heard.unwrap().unwrap().into_text().unwrap();
    assert!(text.contains("plan_changed"), "{text}");
}

#[tokio::test]
async fn a_device_hears_of_new_customization_revisions() {
    let host = Host::start(ServeConfig::default()).await;
    let phone = host.devices.issue("Phone", None).unwrap();
    let mut socket = host.open(&phone.token).await.unwrap();
    let hello = r#"{"v":1,"type":"subscribe","types":["customization_changed"]}"#;
    socket.send(Message::text(hello)).await.unwrap();
    host.until(&[&phone]).await;

    host.revisions.send_replace(CustomizationRevision(2));
    let heard = tokio::time::timeout(SOON, socket.next()).await.unwrap();
    let text = heard.unwrap().unwrap().into_text().unwrap();
    let notice: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        notice,
        serde_json::json!({ "v": 1, "type": "customization_changed", "revision": 2 })
    );
}
