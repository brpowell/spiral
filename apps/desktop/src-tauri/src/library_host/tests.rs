use super::*;
use crate::source_test_support::TempDir;
use spiral_host_api::Authenticator;
use std::net::{Shutdown, TcpStream};
use std::time::Instant;

/// Settings kept in memory, shared with the test.
#[derive(Clone)]
struct SharedSettings(Arc<Mutex<HostWanted>>);

impl SharedSettings {
    fn update(&self, change: impl FnOnce(&mut HostWanted)) {
        change(&mut self.0.lock().unwrap());
    }

    fn port(&self) -> Option<u16> {
        self.0.lock().unwrap().port
    }
}

impl HostSettings for SharedSettings {
    fn wanted(&self) -> HostWanted {
        self.0.lock().unwrap().clone()
    }

    fn save_port(&self, port: u16) -> Result<(), String> {
        self.0.lock().unwrap().port = Some(port);
        Ok(())
    }
}

/// What the fake advertiser was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Advertised {
    Start(Advertisement),
    Stop(u16),
}

/// Records starts and stops instead of touching the network.
#[derive(Clone, Default)]
struct RecordingAdvertiser(Arc<Mutex<Vec<Advertised>>>);

struct RecordedAdvertising(u16, Arc<Mutex<Vec<Advertised>>>);

impl HostAdvertiser for RecordingAdvertiser {
    fn start(&self, ad: &Advertisement) -> Option<Box<dyn Advertising>> {
        self.0.lock().unwrap().push(Advertised::Start(ad.clone()));
        Some(Box::new(RecordedAdvertising(ad.port, Arc::clone(&self.0))))
    }
}

impl Advertising for RecordedAdvertising {
    fn stop(self: Box<Self>) {
        self.1.lock().unwrap().push(Advertised::Stop(self.0));
    }
}

struct Fixture {
    tmp: TempDir,
    settings: SharedSettings,
    host: Arc<LibraryHost>,
    published: Arc<Mutex<Vec<HostStatus>>>,
    advertised: RecordingAdvertiser,
    default_port: u16,
    /// Notified on every device added or removed.
    devices_changed: Arc<tokio::sync::Notify>,
    /// How many devices events fired.
    devices_events: Arc<std::sync::atomic::AtomicUsize>,
    /// Every presence change the listener was told of.
    presence: AsyncMutex<tokio::sync::mpsc::UnboundedReceiver<ConnectedDevices>>,
    /// Notified on every download plan or held-set change.
    downloads_changed: Arc<tokio::sync::Notify>,
}

impl Fixture {
    /// A host switched on, over the library `Spiral A`, whose first start
    /// tries a port that is free now.
    fn new(label: &str) -> Self {
        Self::with(label, |_| {})
    }

    fn with(label: &str, change: impl FnOnce(&mut HostWanted)) -> Self {
        Self::build(label, change, true)
    }

    /// Like [`with`](Self::with), with devices available or not.
    fn build(label: &str, change: impl FnOnce(&mut HostWanted), available: bool) -> Self {
        let tmp = TempDir::new(&format!("library-host-{label}"));
        let library_root = library(&tmp, "Spiral A");
        let mut wanted = HostWanted {
            enabled: true,
            port: None,
            library_root,
        };
        change(&mut wanted);
        let settings = SharedSettings(Arc::new(Mutex::new(wanted)));
        let default_port = free_port();
        let config = HostConfig {
            host_dir: tmp.0.join("app-data/host"),
            cache_dir: tmp.0.join("cache/host-artwork"),
            private_dirs: vec![tmp.0.join("app-data"), tmp.0.join("cache")],
            host_name: "Test Mac".into(),
            local_name: Some("Test-Mac.local".into()),
            default_port,
            serve: ServeConfig {
                drain_timeout: Duration::from_millis(300),
                ..ServeConfig::default()
            },
        };
        let published = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&published);
        let advertised = RecordingAdvertiser::default();
        let devices_changed = Arc::new(tokio::sync::Notify::new());
        let devices_events = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (presence_sink, presence) = tokio::sync::mpsc::unbounded_channel();
        let downloads_changed = Arc::new(tokio::sync::Notify::new());
        let host = Arc::new(
            LibraryHost::new(
                config,
                settings.clone(),
                ConfirmBridge::new(Duration::from_secs(60), |_| {}),
                move |status: &HostStatus| sink.lock().unwrap().push(status.clone()),
            )
            .with_availability(available)
            .with_advertiser(advertised.clone())
            .with_devices_listener({
                let changed = Arc::clone(&devices_changed);
                let events = Arc::clone(&devices_events);
                move || {
                    events.fetch_add(1, Ordering::SeqCst);
                    changed.notify_one()
                }
            })
            .with_presence_listener(move |connected: &ConnectedDevices| {
                let _ = presence_sink.send(connected.clone());
            })
            .with_downloads_listener({
                let changed = Arc::clone(&downloads_changed);
                move || changed.notify_one()
            }),
        );
        Fixture {
            downloads_changed,
            devices_changed,
            devices_events,
            presence: AsyncMutex::new(presence),
            tmp,
            settings,
            host,
            published,
            advertised,
            default_port,
        }
    }

    /// The next presence change the listener is told of.
    async fn next_presence(&self) -> ConnectedDevices {
        let mut presence = self.presence.lock().await;
        tokio::time::timeout(Duration::from_secs(2), presence.recv())
            .await
            .expect("told of a presence change")
            .expect("the listener is alive")
    }

    fn host_dir(&self) -> PathBuf {
        self.tmp.0.join("app-data/host")
    }

    fn last_published(&self) -> Option<HostStatus> {
        self.published.lock().unwrap().last().cloned()
    }

    /// The advertiser's calls so far, cleared.
    fn take_advertised(&self) -> Vec<Advertised> {
        std::mem::take(&mut self.advertised.0.lock().unwrap())
    }
}

/// A Spiral folder named `name` with a fresh `Library.db`.
fn library(tmp: &TempDir, name: &str) -> PathBuf {
    let root = tmp.dir(name);
    crate::db::open_library(&settings::database_path_for_root(&root)).unwrap();
    root
}

/// Tests that bind ports take turns, so one's fallback ports are never
/// another's default.
static PORTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A port nothing listens on right now, with the [`FALLBACK_PORTS`] after it
/// free too. Picked at random below the ephemeral range, where the OS hands
/// out ports in order to everything else.
fn free_port() -> u16 {
    use std::hash::{BuildHasher, RandomState};
    let random = RandomState::new();
    for attempt in 0u32.. {
        let port = 20_000 + (random.hash_one(attempt) % 20_000) as u16;
        let free = (port..=port + FALLBACK_PORTS).all(|p| {
            std::net::TcpListener::bind(("0.0.0.0", p)).is_ok()
                && std::net::TcpListener::bind(("::", p)).is_ok()
        });
        if free {
            return port;
        }
    }
    unreachable!()
}

/// Whether something accepts TCP connections on `port` over IPv4 loopback.
fn accepts(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(1),
    )
    .is_ok()
}

fn assert_running(status: &HostStatus, port: u16) {
    assert!(status.enabled, "{status:?}");
    assert!(status.running, "{status:?}");
    assert_eq!(status.port, Some(port), "{status:?}");
    assert_eq!(status.error, None, "{status:?}");
    assert!(accepts(port), "port {port} accepts connections");
}

#[test]
fn the_desktop_serve_config_is_valid() {
    let config = ServeConfig {
        drain_timeout: DRAIN_TIMEOUT,
        ..ServeConfig::default()
    };
    config.validate().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_when_switched_on_and_stops_when_switched_off() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("on-off");
    let status = fx.host.apply().await;
    assert_running(&status, fx.default_port);
    assert_eq!(fx.last_published(), Some(status.clone()));
    assert_eq!(fx.host.status().port, Some(fx.default_port));

    // Applying again leaves it running on the same port.
    assert_running(&fx.host.apply().await, fx.default_port);

    fx.settings.update(|w| w.enabled = false);
    let status = fx.host.apply().await;
    assert!(!status.enabled && !status.running, "{status:?}");
    // The saved port stays, so devices find it there next time.
    assert_eq!(status.port, Some(fx.default_port));
    assert!(!accepts(fx.default_port), "the port closes");
    assert_eq!(fx.last_published(), Some(status));
}

#[tokio::test(flavor = "multi_thread")]
async fn off_by_default_it_opens_nothing() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::with("off", |w| w.enabled = false);
    let status = fx.host.apply().await;
    assert_eq!(
        status,
        HostStatus {
            enabled: false,
            ..HostStatus::default()
        }
    );
    assert!(!fx.host_dir().join(spiral_host_api::DEVICES_FILE).exists());
    assert!(!fx.host_dir().join(spiral_host_api::IDENTITY_FILE).exists());
    assert_eq!(fx.settings.port(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_devices_it_never_starts_though_switched_on() {
    let _ports = PORTS.lock().await;
    // Switched on, as a dev build may have left settings.json.
    let fx = Fixture::build("gated", |w| w.enabled = true, false);
    let app_data = fx.tmp.0.join("app-data");

    assert!(!fx.host.is_available());
    let disabled = Some(HostError::Disabled);
    assert_eq!(fx.host.apply().await.error, disabled);
    assert_eq!(fx.host.restart().await.error, disabled);
    assert_eq!(fx.host.stop().await.error, disabled);
    assert!(!fx.host.status().running);

    assert!(!accepts(fx.default_port), "no port opens");
    assert_eq!(fx.settings.port(), None, "no port is saved");
    assert!(fx.settings.wanted().enabled, "the switch is left as it was");
    assert!(fx.take_advertised().is_empty(), "nothing is advertised");
    assert!(fx.last_published().is_none(), "no status event");
    assert!(!fx.host_dir().exists(), "no host folder");
    assert!(!app_data.exists());
    assert!(!fx.tmp.0.join("cache").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn without_devices_its_commands_refuse() {
    let fx = Fixture::build("gated-commands", |w| w.enabled = true, false);
    let disabled = HostError::Disabled;
    assert_eq!(fx.host.ensure_available(), Err(disabled.clone()));
    assert_eq!(fx.host.list_devices().await, Err(disabled.clone()));
    assert_eq!(
        fx.host.revoke_device("dev-1".into()).await,
        Err(disabled.clone())
    );
    assert_eq!(fx.host.open_pairing().await.err(), Some(disabled.clone()));
    assert_eq!(fx.host.devices().await.err(), Some(disabled.clone()));
    assert_eq!(fx.host.identity().await.err(), Some(disabled));
    assert!(!fx.host_dir().exists(), "no host folder");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_devices_a_store_left_by_a_dev_build_stays_shut() {
    let fx = Fixture::build("gated-left", |w| w.enabled = true, false);
    {
        let store = DeviceStore::open(&fx.host_dir()).unwrap();
        store.issue("iPhone", None).unwrap();
    }
    assert_eq!(fx.host.list_devices().await, Err(HostError::Disabled));
    assert_eq!(
        fx.host.revoke_device("dev-1".into()).await,
        Err(HostError::Disabled)
    );
    assert_eq!(fx.host.apply().await.error, Some(HostError::Disabled));
    assert!(!fx.host_dir().join(spiral_host_api::IDENTITY_FILE).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_library_change_restarts_it_on_the_new_library() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("restart");
    assert_running(&fx.host.apply().await, fx.default_port);
    let first = fx.tmp.0.join("Spiral A");
    assert_eq!(fx.host.serving().await, Some((first, fx.default_port)));

    let second = library(&fx.tmp, "Spiral B");
    fx.settings.update(|w| w.library_root = second.clone());
    assert_running(&fx.host.apply().await, fx.default_port);
    assert_eq!(
        fx.host.serving().await,
        Some((second.clone(), fx.default_port))
    );

    // A restart on the same library starts it afresh, on the same port.
    assert_running(&fx.host.restart().await, fx.default_port);
    assert_eq!(fx.host.serving().await, Some((second, fx.default_port)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_library_shows_in_status_and_frees_the_port() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("missing");
    assert_running(&fx.host.apply().await, fx.default_port);

    let gone = fx.tmp.0.join("Not There");
    fx.settings.update(|w| w.library_root = gone.clone());
    let status = fx.host.restart().await;
    assert!(status.enabled && !status.running, "{status:?}");
    assert_eq!(
        status.error,
        Some(HostError::LibraryMissing {
            path: settings::database_path_for_root(&gone)
                .display()
                .to_string()
        })
    );
    assert!(!accepts(fx.default_port));
    assert_eq!(fx.host.serving().await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_port_is_kept_for_the_next_start() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("port-kept");
    assert_eq!(fx.settings.port(), None);
    assert_running(&fx.host.apply().await, fx.default_port);
    assert_eq!(fx.settings.port(), Some(fx.default_port));

    fx.host.stop().await;
    assert!(!accepts(fx.default_port));
    assert_running(&fx.host.apply().await, fx.default_port);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_default_port_moves_to_a_free_one_and_keeps_it() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("default-taken");
    let _taken = std::net::TcpListener::bind(("::", fx.default_port))
        .or_else(|_| std::net::TcpListener::bind(("0.0.0.0", fx.default_port)))
        .unwrap();
    let status = fx.host.apply().await;
    let port = status.port.unwrap();
    assert_ne!(port, fx.default_port);
    assert_running(&status, port);
    assert_eq!(fx.settings.port(), Some(port));

    // After a restart it comes back on the port it picked.
    fx.host.stop().await;
    assert_running(&fx.host.apply().await, port);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_saved_port_is_reported_not_moved() {
    let _ports = PORTS.lock().await;
    let saved = free_port();
    let fx = Fixture::with("saved-taken", |w| w.port = Some(saved));
    let taken = std::net::TcpListener::bind(("0.0.0.0", saved)).unwrap();
    let status = fx.host.apply().await;
    assert!(status.enabled && !status.running, "{status:?}");
    assert_eq!(status.port, Some(saved));
    assert_eq!(status.error, Some(HostError::PortInUse { port: saved }));
    assert_eq!(fx.settings.port(), Some(saved), "the saved port stays");

    // Once it's free, the next try starts there.
    drop(taken);
    assert_running(&fx.host.apply().await, saved);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_insecure_host_folder_shows_in_status() {
    let _ports = PORTS.lock().await;
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new("insecure");
    std::fs::create_dir_all(fx.host_dir()).unwrap();
    std::fs::set_permissions(fx.host_dir(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let status = fx.host.apply().await;
    assert!(status.enabled && !status.running, "{status:?}");
    assert!(
        matches!(status.error, Some(HostError::InsecureFolder { .. })),
        "{status:?}"
    );
    assert!(!accepts(fx.default_port));
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_open_elsewhere_show_in_status() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("in-use");
    // As if dev-host had the same folder.
    let elsewhere = DeviceStore::open(&fx.host_dir()).unwrap();
    let status = fx.host.apply().await;
    assert!(
        matches!(status.error, Some(HostError::DevicesInUse { .. })),
        "{status:?}"
    );
    assert!(!status.running);
    assert!(matches!(
        fx.host.list_devices().await,
        Err(HostError::DevicesInUse { .. })
    ));

    drop(elsewhere);
    assert_running(&fx.host.apply().await, fx.default_port);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_finishes_within_the_drain_bound() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("drain");
    assert_running(&fx.host.apply().await, fx.default_port);
    // Connections that never finish their handshake, and one half-closed.
    let idle: Vec<TcpStream> = (0..4)
        .map(|_| TcpStream::connect(("127.0.0.1", fx.default_port)).unwrap())
        .collect();
    idle[0].shutdown(Shutdown::Write).unwrap();

    let started = Instant::now();
    let status = fx.host.stop().await;
    assert!(
        started.elapsed() <= fx.host.stop_bound(),
        "stopped in {:?}",
        started.elapsed()
    );
    assert!(status.enabled && !status.running, "{status:?}");
    assert!(!accepts(fx.default_port));
}

#[test]
fn a_blocking_stop_on_quit_returns_within_the_bound() {
    let _ports = PORTS.blocking_lock();
    let fx = Fixture::new("quit");
    let status = tauri::async_runtime::block_on(fx.host.apply());
    assert_running(&status, fx.default_port);
    let _idle = TcpStream::connect(("127.0.0.1", fx.default_port)).unwrap();

    let started = Instant::now();
    assert!(fx.host.stop_blocking(), "finished in time");
    assert!(started.elapsed() <= fx.host.stop_bound() + Duration::from_millis(100));
    assert!(!accepts(fx.default_port));
}

#[tokio::test(flavor = "multi_thread")]
async fn revoke_goes_through_the_one_shared_store() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("revoke");
    assert_running(&fx.host.apply().await, fx.default_port);
    let store = fx.host.devices().await.unwrap();
    assert!(Arc::ptr_eq(&store, &fx.host.devices().await.unwrap()));
    // The server holds the same store: a second one can't open.
    assert!(matches!(
        DeviceStore::open(&fx.host_dir()),
        Err(DeviceStoreError::InUse { .. })
    ));

    let issued = store.issue("Bryan's iPhone", None).unwrap();
    assert_eq!(
        fx.host.list_devices().await.unwrap(),
        vec![PairedDeviceInfo {
            id: issued.device.id.clone(),
            name: "Bryan's iPhone".into(),
            paired_at_ms: issued.device.created_at_ms,
            // Pairing counts as being seen.
            last_seen_at_ms: Some(issued.device.created_at_ms),
            last_synced_at_ms: None,
            last_synced_rev: None,
            supports_downloads: false,
            free_bytes: None,
            total_bytes: None,
            shape: None,
        }]
    );
    let auth = DeviceAuth::new(Arc::clone(&store));
    assert!(auth.authenticate(&issued.token).await.is_some());
    assert_eq!(
        fx.host.connected_devices().await.connected,
        std::slice::from_ref(&issued.device.id)
    );

    assert!(fx
        .host
        .revoke_device(issued.device.id.clone())
        .await
        .unwrap());
    // A revoked device drops out at once.
    assert!(fx.host.connected_devices().await.connected.is_empty());
    assert!(fx.host.list_devices().await.unwrap().is_empty());
    assert!(auth.authenticate(&issued.token).await.is_none());
    assert!(!fx.host.revoke_device(issued.device.id).await.unwrap());
}

/// The device page reads a device's plan and held set through the shared
/// store, and its edits land there, stamped by the host. Each change, the
/// page's or the device's own report, reaches the downloads listener.
#[tokio::test]
async fn the_device_page_reads_and_edits_downloads_through_the_store() {
    use spiral_sync::{HeldInventory, HeldReport, HeldTrack, OverrideState};
    let fx = Fixture::new("downloads");
    let store = fx.host.devices().await.unwrap();
    let id = store.issue("iPhone", None).unwrap().device.id;
    store
        .store_hello(&id, true, Some(5_000), Some(9_000))
        .unwrap();
    let listed = fx.host.list_devices().await.unwrap();
    assert!(listed[0].supports_downloads);
    assert_eq!(listed[0].free_bytes, Some(5_000));
    assert_eq!(listed[0].total_bytes, Some(9_000));

    let (plan, held) = fx.host.download_state(id.clone()).await.unwrap().unwrap();
    assert!(!plan.auto);
    assert_eq!(held.len(), 0);

    let changed = || tokio::time::timeout(Duration::from_secs(2), fx.downloads_changed.notified());
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    assert!(fx
        .host
        .edit_downloads(
            id.clone(),
            vec![
                PlanEdit::Pin {
                    track_ids: vec!["a".into(), "b".into()],
                    at_ms: 0,
                },
                PlanEdit::Exclude {
                    track_ids: vec!["b".into()],
                    at_ms: 0,
                },
            ],
        )
        .await
        .unwrap());
    changed().await.expect("told of the page's edit");
    let (plan, _) = fx.host.download_state(id.clone()).await.unwrap().unwrap();
    assert_eq!(plan.override_for("a"), Some(OverrideState::Pinned));
    assert_eq!(plan.override_for("b"), Some(OverrideState::Excluded));
    // Stamped with the host's clock, not the placeholder.
    assert!(plan.tracks["a"].at_ms >= before);

    // The phone confirms what it holds.
    store
        .report_held(
            &id,
            &HeldReport::Inventory(HeldInventory {
                held: vec![HeldTrack {
                    track_id: "a".into(),
                    audio_version: "1".into(),
                }],
            }),
        )
        .unwrap();
    changed().await.expect("told of the device's report");
    let (_, held) = fx.host.download_state(id.clone()).await.unwrap().unwrap();
    assert_eq!(held.audio_version("a"), Some("1"));

    // Switching on, with everything.
    assert!(fx
        .host
        .edit_downloads(
            id.clone(),
            vec![PlanEdit::SwitchOn {
                clear_exclusions: true,
                at_ms: 0,
            },],
        )
        .await
        .unwrap());
    let (plan, _) = fx.host.download_state(id.clone()).await.unwrap().unwrap();
    assert!(plan.auto);
    assert_eq!(
        plan.override_for("b"),
        None,
        "downloading everything clears it"
    );
}

#[tokio::test]
async fn downloads_of_an_unknown_device_are_none() {
    let fx = Fixture::new("downloads-unknown");
    // No store yet: nothing is created to answer.
    assert_eq!(fx.host.download_state("nope".into()).await.unwrap(), None);
    assert!(!fx.host_dir().join(DEVICES_FILE).exists());
    fx.host.devices().await.unwrap();
    assert_eq!(fx.host.download_state("nope".into()).await.unwrap(), None);
    assert!(!fx
        .host
        .edit_downloads(
            "nope".into(),
            vec![PlanEdit::Pin {
                track_ids: vec!["a".into()],
                at_ms: 0,
            }],
        )
        .await
        .unwrap());
}

#[tokio::test]
async fn without_devices_downloads_refuse() {
    let fx = Fixture::build("downloads-disabled", |_| {}, false);
    assert_eq!(
        fx.host.download_state("x".into()).await,
        Err(HostError::Disabled)
    );
    assert_eq!(
        fx.host.edit_downloads("x".into(), Vec::new()).await,
        Err(HostError::Disabled)
    );
}

/// Settings reloads its list whenever a device comes or goes, whoever did
/// it: here the store directly, as `DELETE /v1/devices/self` does.
#[tokio::test]
async fn device_changes_reach_the_listener() {
    let fx = Fixture::new("devices-changed");
    let store = fx.host.devices().await.unwrap();
    let changed = || tokio::time::timeout(Duration::from_secs(2), fx.devices_changed.notified());
    let issued = store.issue("iPhone", None).unwrap();
    changed().await.expect("told of the new device");
    assert!(store.revoke(&issued.device.id).unwrap());
    changed().await.expect("told of the removed device");
}

/// A burst of changes, such as a device renaming itself over and over,
/// reloads Settings once, even one that runs longer than the wait.
#[tokio::test]
async fn a_burst_of_device_changes_is_one_event() {
    let fx = Fixture::new("devices-burst");
    let store = fx.host.devices().await.unwrap();
    for i in 0..5 {
        store.issue(&format!("iPhone {i}"), None).unwrap();
        // Lets the listener see each change on its own, and spreads the
        // burst over more than one wait.
        tokio::time::sleep(DEVICES_EVENT_DEBOUNCE / 3).await;
    }
    tokio::time::timeout(Duration::from_secs(2), fx.devices_changed.notified())
        .await
        .expect("told of the new devices");
    tokio::time::sleep(DEVICES_EVENT_DEBOUNCE * 3).await;
    assert_eq!(fx.devices_events.load(Ordering::SeqCst), 1);
}

/// Opening Settings › Devices with the host off lists nothing and creates
/// no folder or database.
#[tokio::test]
async fn listing_with_no_store_creates_nothing() {
    let fx = Fixture::with("list-off", |w| w.enabled = false);
    assert!(fx.host.list_devices().await.unwrap().is_empty());
    assert!(!fx.host.revoke_device("nope".into()).await.unwrap());
    assert!(!fx.host_dir().exists());
    assert!(fx.host.connected_devices().await.connected.is_empty());
}

/// Once the store exists, listing opens it even with the host off.
#[tokio::test]
async fn listing_opens_a_store_left_on_disk() {
    let fx = Fixture::with("list-existing", |w| w.enabled = false);
    let issued = {
        let store = DeviceStore::open(&fx.host_dir()).unwrap();
        store.issue("iPhone", None).unwrap()
    };
    let listed = fx.host.list_devices().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, issued.device.id);
}

/// The presence event follows the store's tracker, and a stop clears it
/// whatever was connected.
#[tokio::test(flavor = "multi_thread")]
async fn presence_reaches_the_listener_and_clears_on_stop() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("presence");
    // Before the store opens there is nothing to report.
    assert_eq!(
        fx.host.connected_devices().await,
        ConnectedDevices::default()
    );
    assert_running(&fx.host.apply().await, fx.default_port);
    let store = fx.host.devices().await.unwrap();
    let issued = store.issue("iPhone", None).unwrap();
    assert!(fx.host.connected_devices().await.connected.is_empty());

    let auth = DeviceAuth::new(Arc::clone(&store));
    assert!(auth.authenticate(&issued.token).await.is_some());
    let connected = ConnectedDevices {
        connected: vec![issued.device.id.clone()],
        syncing: Default::default(),
        downloading: Default::default(),
    };
    assert_eq!(fx.next_presence().await, connected);
    assert_eq!(fx.host.connected_devices().await, connected);

    fx.host.stop().await;
    assert_eq!(fx.next_presence().await, ConnectedDevices::default());
    assert_eq!(
        fx.host.connected_devices().await,
        ConnectedDevices::default()
    );
}

#[test]
fn connected_devices_serialize_as_a_list_of_ids() {
    let connected = ConnectedDevices {
        connected: vec!["a".into(), "b".into()],
        syncing: [("b".to_string(), 42)].into(),
        downloading: [("b".to_string(), vec!["t1".to_string()])].into(),
    };
    assert_eq!(
        serde_json::to_value(&connected).unwrap(),
        serde_json::json!({
            "connected": ["a", "b"],
            "syncing": { "b": 42 },
            "downloading": { "b": ["t1"] },
        })
    );
}

#[test]
fn errors_serialize_with_their_kind() {
    let json = serde_json::to_value(HostError::PortInUse { port: 47474 }).unwrap();
    assert_eq!(
        json,
        serde_json::json!({ "kind": "portInUse", "port": 47474 })
    );
    assert_eq!(
        serde_json::to_value(HostError::Disabled).unwrap(),
        serde_json::json!({ "kind": "disabled" })
    );
    let json = serde_json::to_value(HostStatus {
        enabled: true,
        error: Some(HostError::LibraryMissing {
            path: "/x/Library.db".into(),
        }),
        ..HostStatus::default()
    })
    .unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "enabled": true,
            "running": false,
            "port": null,
            "addresses": [],
            "error": { "kind": "libraryMissing", "path": "/x/Library.db" },
        })
    );
}

#[test]
fn lan_addresses_leave_out_loopback_and_link_local() {
    for ip in [
        "127.0.0.1",
        "169.254.1.2",
        "::1",
        "fe80::1",
        "0.0.0.0",
        "ff02::1",
    ] {
        assert!(!is_lan_address(&ip.parse().unwrap()), "{ip}");
    }
    for ip in ["192.168.1.20", "10.0.0.2", "fd00::20", "2001:db8::1"] {
        assert!(is_lan_address(&ip.parse().unwrap()), "{ip}");
    }
    let listed = lan_addresses(false);
    assert!(listed.len() <= MAX_ADDRESSES);
    assert!(listed.iter().all(|a| !a.contains(':')), "{listed:?}");
}

fn interface(name: &str, ip: &str) -> InterfaceAddress {
    InterfaceAddress {
        name: name.into(),
        index: Some(4),
        ip: ip.parse().unwrap(),
        point_to_point: false,
    }
}

/// The iPhone run found an invite listing the Xcode / CoreDevice tunnel's
/// `fd47:e12a:4236::2` from `utun8`. Codes list what host-api's filter keeps.
#[test]
fn codes_leave_out_tunnels_vpns_link_local_and_loopback() {
    let interfaces = [
        interface("lo0", "127.0.0.1"),
        interface("lo0", "::1"),
        interface("en0", "fe80::1c2b:3c4d:5e6f:7a8b"),
        interface("utun8", "fd47:e12a:4236::2"),
        interface("utun4", "10.99.0.2"),
        interface("wg0", "10.8.0.2"),
        interface("en0", "2001:db8::20"),
        interface("en0", "fd12:3456::20"),
        interface("en0", "192.168.1.20"),
        interface("en1", "10.0.1.7"),
    ];
    assert_eq!(
        pick_lan_addresses(true, &interfaces),
        ["192.168.1.20", "10.0.1.7", "fd12:3456::20", "2001:db8::20"]
    );
    assert_eq!(
        pick_lan_addresses(false, &interfaces),
        ["192.168.1.20", "10.0.1.7"]
    );
    let status = HostStatus {
        enabled: true,
        running: true,
        port: Some(47474),
        addresses: pick_lan_addresses(true, &interfaces),
        error: None,
    };
    let (hosts, _) = add_device::invite_hosts(&status).unwrap();
    assert_eq!(hosts.len(), 4);
    assert!(hosts.iter().all(|ip| !ip.to_string().starts_with("fd47")));
}

#[test]
fn computer_names_drop_dot_local_and_blank() {
    assert_eq!(
        clean_computer_name("Studio-Mac.local\n").as_deref(),
        Some("Studio-Mac")
    );
    assert_eq!(
        clean_computer_name("Bryan's MacBook Pro").as_deref(),
        Some("Bryan's MacBook Pro")
    );
    assert_eq!(clean_computer_name("  \n"), None);
}

#[test]
fn local_names_take_the_first_label_if_it_is_valid() {
    assert_eq!(
        local_name_from("Studio-Mac\n").as_deref(),
        Some("Studio-Mac.local")
    );
    assert_eq!(
        local_name_from("studio.example.com").as_deref(),
        Some("studio.local")
    );
    assert_eq!(local_name_from("Bryan's Mac"), None);
    assert_eq!(local_name_from(""), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_advertises_while_it_runs() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("advertise");
    let port = fx.default_port;
    assert_running(&fx.host.apply().await, port);
    let pin = fx.host.identity().await.unwrap().spki_sha256();
    let ad = Advertisement {
        name: "Test Mac".into(),
        port,
        spki_sha256: pin,
        v6: fx.host.listening_v6.load(Ordering::Relaxed),
    };
    assert_eq!(fx.take_advertised(), [Advertised::Start(ad.clone())]);

    // Unchanged settings leave the advertisement alone.
    fx.host.apply().await;
    assert_eq!(fx.take_advertised(), []);

    // A restart says goodbye, then advertises again.
    assert_running(&fx.host.restart().await, port);
    assert_eq!(
        fx.take_advertised(),
        [Advertised::Stop(port), Advertised::Start(ad.clone())]
    );

    fx.host.stop().await;
    assert_eq!(fx.take_advertised(), [Advertised::Stop(port)]);

    fx.host.apply().await;
    fx.settings.update(|w| w.enabled = false);
    fx.host.apply().await;
    assert_eq!(
        fx.take_advertised(),
        [Advertised::Start(ad), Advertised::Stop(port)]
    );
}

#[test]
fn quitting_stops_advertising() {
    let _ports = PORTS.blocking_lock();
    let fx = Fixture::new("advertise-quit");
    tauri::async_runtime::block_on(fx.host.apply());
    assert!(matches!(fx.take_advertised()[..], [Advertised::Start(_)]));
    assert!(fx.host.stop_blocking(), "finished in time");
    assert_eq!(fx.take_advertised(), [Advertised::Stop(fx.default_port)]);
}

/// An advertiser that can't start leaves the host serving.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_advertisement_still_serves() {
    struct Broken;
    impl HostAdvertiser for Broken {
        fn start(&self, _: &Advertisement) -> Option<Box<dyn Advertising>> {
            None
        }
    }
    let _ports = PORTS.lock().await;
    let mut fx = Fixture::new("advertise-broken");
    let host = Arc::try_unwrap(fx.host)
        .ok()
        .unwrap()
        .with_advertiser(Broken);
    fx.host = Arc::new(host);
    assert_running(&fx.host.apply().await, fx.default_port);
    fx.host.stop().await;
    assert!(!accepts(fx.default_port));
}

#[tokio::test(flavor = "multi_thread")]
async fn add_device_opens_the_window_only_while_running_and_closes_it() {
    use spiral_host_api::{CloseReason, WindowStatus};
    let _ports = PORTS.lock().await;
    let fx = Fixture::with("add-device", |w| w.enabled = false);
    fx.host.apply().await;
    assert!(matches!(
        fx.host.open_pairing().await,
        Err(HostError::NotRunning)
    ));
    assert_eq!(fx.host.pairing_window().status(), WindowStatus::Closed);

    fx.settings.update(|w| w.enabled = true);
    let status = fx.host.apply().await;
    assert_running(&status, fx.default_port);
    if status.addresses.is_empty() {
        // No network here: nothing to invite to.
        assert!(matches!(
            fx.host.open_pairing().await,
            Err(HostError::NoAddresses)
        ));
        return;
    }
    let opened = fx.host.open_pairing().await.unwrap();
    let invite = spiral_sync::PairingInvite::parse(&opened.uri).unwrap();
    assert_eq!(
        invite.spki_sha256,
        fx.host.identity().await.unwrap().spki_sha256()
    );
    assert_eq!(invite.port, fx.default_port);
    assert!(invite
        .hosts
        .iter()
        .all(|ip| status.addresses.contains(&ip.to_string())));
    assert!((100_000..=120_000).contains(&opened.expires_in_ms));
    assert_eq!(opened.qr.modules.len(), opened.qr.size * opened.qr.size);
    assert!(matches!(
        fx.host.pairing_window().status(),
        WindowStatus::Open { .. }
    ));

    // Another generation's close leaves it open; its own closes it.
    assert!(!fx.host.close_pairing(opened.generation + 1));
    assert!(fx.host.close_pairing(opened.generation));
    assert_eq!(fx.host.pairing_window().status(), WindowStatus::Closed);
    assert!(!fx.host.close_pairing(opened.generation));

    // Stopping the host closes an open window.
    fx.host.open_pairing().await.unwrap();
    fx.host.stop().await;
    let state = fx.host.pairing_window().subscribe().borrow().clone();
    assert_eq!(state.status, WindowStatus::Closed);
    assert_eq!(state.close_reason, Some(CloseReason::Closed));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_invite_says_where_the_host_is() {
    let _ports = PORTS.lock().await;
    let fx = Fixture::with("invite-hint", |w| w.enabled = true);
    let status = fx.host.apply().await;
    assert_running(&status, fx.default_port);
    if status.addresses.is_empty() {
        return;
    }
    // A paired device reconnects from these, so they must be the host's.
    let opened = fx.host.open_pairing().await.unwrap();
    let invite = spiral_sync::PairingInvite::parse(&opened.uri).unwrap();
    assert_eq!(
        invite.spki_sha256,
        fx.host.identity().await.unwrap().spki_sha256()
    );
    assert_eq!(invite.port, fx.default_port);
    assert_eq!(invite.local_name.as_deref(), Some("Test-Mac.local"));
    assert!(invite
        .hosts
        .iter()
        .all(|ip| status.addresses.contains(&ip.to_string())));
    fx.host.close_pairing(opened.generation);
}

/// `open_pairing` racing a stop: the stop lands while the open waits for the
/// identity (held here to land it deterministically; in the app the gap was
/// the drain, while the published status still said running). The open must
/// see the host stopped and open nothing, and the next start must not serve
/// a window opened for the stopped host.
#[tokio::test(flavor = "multi_thread")]
async fn open_pairing_racing_a_stop_opens_nothing() {
    use spiral_host_api::WindowStatus;
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("race-stop");
    let status = fx.host.apply().await;
    assert_running(&status, fx.default_port);
    fx.host.identity().await.unwrap();
    let held = fx.host.identity.lock().await;
    let host = Arc::clone(&fx.host);
    let opening = tokio::spawn(async move { host.open_pairing().await.map(|i| i.generation) });
    tokio::time::sleep(Duration::from_millis(100)).await;

    let stopped = fx.host.stop().await;
    assert!(!stopped.running);
    drop(held);
    assert!(matches!(opening.await.unwrap(), Err(HostError::NotRunning)));
    assert_eq!(fx.host.pairing_window().status(), WindowStatus::Closed);

    assert_running(&fx.host.restart().await, fx.default_port);
    assert_eq!(fx.host.pairing_window().status(), WindowStatus::Closed);
    fx.host.stop().await;
}

/// A window opened while no server ran (it can't be through `open_pairing`,
/// but the window is shared) is closed when a server starts.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_closes_a_window_left_open() {
    use spiral_host_api::WindowStatus;
    let _ports = PORTS.lock().await;
    let fx = Fixture::new("start-closes");
    fx.host.pairing_window().open().unwrap();
    assert_running(&fx.host.apply().await, fx.default_port);
    assert_eq!(fx.host.pairing_window().status(), WindowStatus::Closed);
    fx.host.stop().await;
}
