//! The library host: serves this library to paired devices on the LAN, the
//! Settings › Devices switch.
//!
//! [`LibraryHost`] owns the running server and everything it shares with
//! the app: the TLS identity and the one [`DeviceStore`] in
//! `<app data>/host`, and the [`PairingWindow`]. It is managed as
//! `Arc<LibraryHost>` app state. The window stays closed until the Connect a device
//! dialog opens it ([`add_device`]), which also asks the user to confirm
//! each device.
//!
//! Its settings ([`settings::LibraryHostSettings`]) say whether it runs and
//! on which port. It starts at launch when on, restarts when the Spiral folder
//! changes, and drains on quit. A failure to start never panics: it shows in
//! [`HostStatus::error`] while the switch stays on.
//!
//! While it runs it advertises itself over Bonjour ([`advertise`]), a hint
//! for finding it, never trusted as identity.
//!
//! A build without devices ([`gate`]) never starts it: it opens no port and
//! creates no files, and every devices command answers
//! [`HostError::Disabled`].

use crate::settings;
use advertise::{Advertisement, Advertising, HostAdvertiser};
use serde::Serialize;
use socket2::{Domain, Protocol, Socket, Type};
use spiral_host_api::advertise::{self as lan, InterfaceAddress};
use spiral_host_api::{
    router, serve_tls, DeviceAuth, DeviceStore, DeviceStoreError, HostApi, HostIdentity,
    IdentityError, ListenLog, PairedDevice, Pairing, PairingConfig, PairingConfirm, PairingWindow,
    ServeConfig, SqliteHostLibrary, DEVICES_FILE,
};
use spiral_sync::{DownloadPlan, HeldSet, PlanEdit};
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Mutex as AsyncMutex};
use tokio::task::JoinHandle;

mod add_device;
pub mod customization;
pub mod downloads;
mod gate;
mod listens;
pub use add_device::{ConfirmBridge, PairingInviteInfo, PAIRING_EVENT, PAIRING_REQUEST_EVENT};
pub use downloads::DOWNLOADS_EVENT;
pub use gate::devices_available;

/// The port the first start tries. Outside the ephemeral range, so an
/// outgoing connection can't be holding it.
pub const DEFAULT_PORT: u16 = 47474;

/// Ports tried after the default, one by one, before the OS picks one.
const FALLBACK_PORTS: u16 = 9;

/// Emitted with the [`HostStatus`] whenever it changes.
pub const STATUS_EVENT: &str = "library-host://status";

/// Emitted, with no payload, when a device is added or removed: paired,
/// revoked here, or unpaired from the device itself. Settings reloads its
/// list.
pub const DEVICES_EVENT: &str = "library-host://devices";

/// Emitted with [`ConnectedDevices`] whenever the set of connected devices
/// or what they are syncing changes, and with none when the host stops.
pub const PRESENCE_EVENT: &str = "library-host://presence";

/// In the app data folder: the TLS key and `devices.db`. Never in the
/// Spiral folder, which is copied along with the library.
const HOST_DIR_NAME: &str = "host";

/// In the app cache folder: resized artwork.
const CACHE_DIR_NAME: &str = "host-artwork";

/// How long open connections get to finish on stop or quit before they are
/// closed. Short, so quitting while a device streams doesn't feel stuck.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

/// Past the drain timeout, how long a stop may take to wind down the rest.
const STOP_MARGIN: Duration = Duration::from_millis(500);

/// How long the devices event waits for more changes before it fires, so a
/// burst (renames, a pairing storm) reloads Settings once.
const DEVICES_EVENT_DEBOUNCE: Duration = Duration::from_millis(250);

/// Waits until `changes` has been quiet for [`DEVICES_EVENT_DEBOUNCE`], so
/// every change in a burst folds into one event, however long it runs.
async fn settle<T>(changes: &mut tokio::sync::watch::Receiver<T>) {
    loop {
        changes.borrow_and_update();
        tokio::time::sleep(DEVICES_EVENT_DEBOUNCE).await;
        if !changes.has_changed().unwrap_or(false) {
            return;
        }
    }
}

/// The most addresses the status lists, as many as an invite carries.
const MAX_ADDRESSES: usize = 8;

/// Why the host isn't running though it is switched on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HostError {
    /// The host folder or a file in it could be changed by another user.
    /// `reason` says how to fix it.
    InsecureFolder { path: String, reason: String },
    /// Another program has the paired devices open, such as `dev-host`
    /// pointed at the same folder.
    DevicesInUse { path: String },
    /// The saved port is taken. The host doesn't move to another one, since
    /// paired devices look for it there.
    PortInUse { port: u16 },
    /// The Spiral folder has no `Library.db`.
    LibraryMissing { path: String },
    /// Connect a device needs the host running.
    NotRunning,
    /// Connect a device found no address a device on the LAN could reach.
    NoAddresses,
    /// This build doesn't ship devices ([`devices_available`]).
    Disabled,
    /// Anything else, as a message.
    Other { message: String },
}

impl HostError {
    fn other(message: impl Into<String>) -> Self {
        HostError::Other {
            message: message.into(),
        }
    }
}

impl From<IdentityError> for HostError {
    fn from(error: IdentityError) -> Self {
        match error {
            IdentityError::Insecure { path, reason } => HostError::InsecureFolder {
                path: path.display().to_string(),
                reason,
            },
            other => HostError::other(other.to_string()),
        }
    }
}

impl From<DeviceStoreError> for HostError {
    fn from(error: DeviceStoreError) -> Self {
        match error {
            DeviceStoreError::Insecure { path, reason } => HostError::InsecureFolder {
                path: path.display().to_string(),
                reason,
            },
            DeviceStoreError::InUse { path } => HostError::DevicesInUse {
                path: path.display().to_string(),
            },
            other => HostError::other(other.to_string()),
        }
    }
}

/// What Settings › Devices shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    /// The switch.
    pub enabled: bool,
    pub running: bool,
    /// The port it listens on, or the saved one while it doesn't.
    pub port: Option<u16>,
    /// This machine's LAN addresses while it runs, IPv4 first.
    pub addresses: Vec<String>,
    pub error: Option<HostError>,
}

/// A paired device, as Settings › Devices lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedDeviceInfo {
    pub id: String,
    /// From the device: show it as plain text.
    pub name: String,
    /// Unix milliseconds.
    pub paired_at_ms: i64,
    /// Unix milliseconds, to within a minute. `None` if it never connected
    /// after pairing.
    pub last_seen_at_ms: Option<i64>,
    /// When it last caught up: said it holds the library up to
    /// `last_synced_rev`, or reported the downloads it holds.
    /// Unix milliseconds, to within a minute. `None` until it syncs after
    /// pairing.
    pub last_synced_at_ms: Option<i64>,
    /// The library rev it holds, as of `last_synced_at_ms`.
    pub last_synced_rev: Option<u64>,
    /// It can store tracks for offline playback, as its last hello said.
    pub supports_downloads: bool,
    /// Free space for downloads, in bytes, as its last hello said.
    pub free_bytes: Option<u64>,
    /// The size of its storage, in bytes, as its last hello said.
    pub total_bytes: Option<u64>,
    /// What it looks like, as its last hello said.
    pub shape: Option<spiral_sync::DeviceShape>,
}

impl From<PairedDevice> for PairedDeviceInfo {
    fn from(device: PairedDevice) -> Self {
        PairedDeviceInfo {
            id: device.id,
            name: device.name,
            paired_at_ms: device.created_at_ms,
            last_seen_at_ms: device.last_seen_at_ms,
            last_synced_at_ms: device.last_synced_at_ms,
            last_synced_rev: device.last_synced_rev,
            supports_downloads: device.supports_downloads,
            free_bytes: device.free_bytes,
            total_bytes: device.total_bytes,
            shape: device.shape,
        }
    }
}

/// The paired devices connected right now: those holding a live channel
/// open, or that called a moment ago (see
/// [`DevicePresence`](spiral_host_api::DevicePresence)).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedDevices {
    /// Device ids, sorted.
    pub connected: Vec<String>,
    /// Those syncing, by id: how far along, 0 to 100.
    pub syncing: BTreeMap<String, u8>,
    /// The ids of the tracks being sent to each connected device, by its id.
    pub downloading: BTreeMap<String, Vec<String>>,
}

impl ConnectedDevices {
    fn of(store: &DeviceStore) -> Self {
        let connected = store.presence().connected();
        let mut downloading = store.transfers().downloading();
        downloading.retain(|device_id, _| connected.contains(device_id));
        ConnectedDevices {
            connected: connected.into_iter().collect(),
            syncing: store.sync_progress().syncing(),
            downloading,
        }
    }
}

/// Told of each change to the connected devices and their syncs.
type PresenceListener = dyn Fn(&ConnectedDevices) + Send + Sync;

/// What the settings ask for, read each time the host reconciles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostWanted {
    pub enabled: bool,
    /// The saved port, `None` before the first start.
    pub port: Option<u16>,
    /// The Spiral folder, holding `Library.db`.
    pub library_root: PathBuf,
}

/// Where the host's settings live: `settings.json` in the app.
pub trait HostSettings: Send + Sync + 'static {
    fn wanted(&self) -> HostWanted;
    /// Keeps the port the first start picked.
    fn save_port(&self, port: u16) -> Result<(), String>;
}

/// Where the host keeps its files, and how it serves.
#[derive(Debug, Clone)]
pub struct HostConfig {
    /// The TLS key and `devices.db`.
    pub host_dir: PathBuf,
    /// Resized artwork.
    pub cache_dir: PathBuf,
    /// Folders never served, whatever `Library.db` says.
    pub private_dirs: Vec<PathBuf>,
    /// Sent to devices when they pair.
    pub host_name: String,
    /// This computer's multicast DNS name, such as `Studio-Mac.local`: a
    /// hint in pairing invites, for when the addresses go stale.
    pub local_name: Option<String>,
    pub default_port: u16,
    pub serve: ServeConfig,
}

/// The server while it runs.
struct Running {
    library_root: PathBuf,
    port: u16,
    v6: bool,
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    advertising: Option<Box<dyn Advertising>>,
}

/// The library host. See the module docs.
pub struct LibraryHost {
    config: HostConfig,
    settings: Box<dyn HostSettings>,
    window: Arc<PairingWindow>,
    confirm: Arc<dyn PairingConfirm>,
    /// Opened on first use and kept: `DeviceStore` allows one per file, so
    /// the server, pairing and the Settings commands all share this one.
    devices: AsyncMutex<Option<Arc<DeviceStore>>>,
    identity: AsyncMutex<Option<Arc<HostIdentity>>>,
    /// Held across a start or stop, so they never interleave.
    running: AsyncMutex<Option<Running>>,
    status: Mutex<HostStatus>,
    /// Announces the running server on the LAN, if set.
    advertiser: Option<Box<dyn HostAdvertiser>>,
    /// Whether the running server has an IPv6 socket, for [`status`](Self::status).
    listening_v6: AtomicBool,
    on_status: Box<dyn Fn(&HostStatus) + Send + Sync>,
    /// Told when a device is added or removed, once the store is open.
    on_devices: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Told when the connected devices change, once the store is open.
    on_presence: Option<Arc<PresenceListener>>,
    /// Told when a device's download plan or held set changes, once the
    /// store is open.
    on_downloads: Option<Arc<dyn Fn() + Send + Sync>>,
    /// What devices show, if set. Kept across restarts of the server.
    customization: Option<Arc<customization::DesktopCustomization>>,
    /// Shares listening history with devices, if set.
    listen_log: Option<Arc<dyn ListenLog>>,
    /// Whether this build ships devices. When not, the host never starts
    /// and touches no files.
    available: bool,
}

impl LibraryHost {
    pub fn new(
        config: HostConfig,
        settings: impl HostSettings,
        confirm: impl PairingConfirm,
        on_status: impl Fn(&HostStatus) + Send + Sync + 'static,
    ) -> Self {
        let wanted = settings.wanted();
        LibraryHost {
            config,
            settings: Box::new(settings),
            window: Arc::new(PairingWindow::default()),
            confirm: Arc::new(confirm),
            devices: AsyncMutex::new(None),
            identity: AsyncMutex::new(None),
            running: AsyncMutex::new(None),
            status: Mutex::new(HostStatus {
                enabled: wanted.enabled,
                port: wanted.port,
                ..HostStatus::default()
            }),
            listening_v6: AtomicBool::new(false),
            on_status: Box::new(on_status),
            on_devices: None,
            on_presence: None,
            on_downloads: None,
            advertiser: None,
            customization: None,
            listen_log: None,
            available: devices_available(),
        }
    }

    /// Overrides whether devices are available, which is otherwise this
    /// build's [`devices_available`].
    pub fn with_availability(mut self, available: bool) -> Self {
        self.available = available;
        self
    }

    /// Whether this build ships devices. See [`gate`].
    pub fn is_available(&self) -> bool {
        self.available
    }

    /// [`HostError::Disabled`] unless devices are available.
    pub fn ensure_available(&self) -> Result<(), HostError> {
        if self.available {
            Ok(())
        } else {
            Err(HostError::Disabled)
        }
    }

    /// Calls `on_devices` whenever a device is added or removed, by anyone.
    pub fn with_devices_listener(mut self, on_devices: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_devices = Some(Arc::new(on_devices));
        self
    }

    /// Calls `on_presence` whenever the connected devices or their syncs change, including
    /// to none when the host stops.
    pub fn with_presence_listener(
        mut self,
        on_presence: impl Fn(&ConnectedDevices) + Send + Sync + 'static,
    ) -> Self {
        self.on_presence = Some(Arc::new(on_presence));
        self
    }

    /// Calls `on_downloads` whenever a device's download plan or held set
    /// changes: an edit on its page, or the device reporting what it holds.
    pub fn with_downloads_listener(
        mut self,
        on_downloads: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        self.on_downloads = Some(Arc::new(on_downloads));
        self
    }

    /// Advertises the server on the LAN while it runs.
    /// Serves `source` to devices as what they show.
    pub fn with_customization(mut self, source: customization::DesktopCustomization) -> Self {
        self.customization = Some(Arc::new(source));
        self
    }

    /// Shares the listening history with devices, adding theirs through `log`.
    pub fn with_listen_log(mut self, log: impl ListenLog) -> Self {
        self.listen_log = Some(Arc::new(log));
        self
    }

    /// Resolves what devices show again, off the async runtime. A no-op
    /// without a customization source.
    pub fn refresh_customization(&self) {
        if let Some(source) = &self.customization {
            let source = Arc::clone(source);
            tauri::async_runtime::spawn_blocking(move || source.refresh());
        }
    }

    pub fn with_advertiser(mut self, advertiser: impl HostAdvertiser) -> Self {
        self.advertiser = Some(Box::new(advertiser));
        self
    }

    /// The pairing window the server checks. The Connect a device UI opens it.
    pub fn pairing_window(&self) -> &Arc<PairingWindow> {
        &self.window
    }

    /// The status, with the addresses read again while it runs (the network
    /// may have changed).
    pub fn status(&self) -> HostStatus {
        let mut status = self.status.lock().unwrap().clone();
        if status.running {
            status.addresses = lan_addresses(self.listening_v6.load(Ordering::Relaxed));
        }
        status
    }

    /// Starts or stops the server to match the settings. A server already
    /// running on the same library and port is left alone.
    pub async fn apply(&self) -> HostStatus {
        self.reconcile(false).await
    }

    /// Like [`apply`](Self::apply), but restarts a running server, so it
    /// reads the library the settings name now.
    pub async fn restart(&self) -> HostStatus {
        self.reconcile(true).await
    }

    /// Stops the server without changing the settings, within
    /// [`stop_bound`](Self::stop_bound).
    pub async fn stop(&self) -> HostStatus {
        if !self.available {
            return disabled_status();
        }
        let mut running = self.running.lock().await;
        if let Some(current) = running.take() {
            self.drain(current).await;
        }
        let wanted = self.settings.wanted();
        self.publish(HostStatus {
            enabled: wanted.enabled,
            port: wanted.port,
            ..HostStatus::default()
        })
    }

    /// Stops the server from outside the async runtime, such as the main
    /// thread on quit, waiting at most [`stop_bound`](Self::stop_bound).
    /// Returns whether it finished in time.
    pub fn stop_blocking(self: &Arc<Self>) -> bool {
        let host = Arc::clone(self);
        let (done, finished) = std::sync::mpsc::channel();
        tauri::async_runtime::spawn(async move {
            host.stop().await;
            let _ = done.send(());
        });
        finished.recv_timeout(self.stop_bound()).is_ok()
    }

    /// The longest a stop takes: the drain timeout and a little to wind down.
    pub fn stop_bound(&self) -> Duration {
        self.config.serve.drain_timeout + STOP_MARGIN
    }

    /// The one device store, opened on first use.
    pub async fn devices(&self) -> Result<Arc<DeviceStore>, HostError> {
        self.ensure_available()?;
        let mut slot = self.devices.lock().await;
        if let Some(store) = slot.as_ref() {
            return Ok(Arc::clone(store));
        }
        let dir = self.config.host_dir.clone();
        let store = tokio::task::spawn_blocking(move || DeviceStore::open(&dir))
            .await
            .map_err(|e| HostError::other(e.to_string()))??;
        let store = Arc::new(store);
        if let Some(on_devices) = &self.on_devices {
            let on_devices = Arc::clone(on_devices);
            let mut changes = store.subscribe();
            // Ends with the store, which lives as long as the host.
            tokio::spawn(async move {
                while changes.changed().await.is_ok() {
                    settle(&mut changes).await;
                    on_devices();
                }
            });
        }
        if let Some(on_downloads) = &self.on_downloads {
            let on_downloads = Arc::clone(on_downloads);
            let mut changes = store.subscribe_downloads();
            // Ends with the store, like the devices listener, and folds a
            // burst (a device reporting, then patching) into one event.
            tokio::spawn(async move {
                while changes.changed().await.is_ok() {
                    settle(&mut changes).await;
                    on_downloads();
                }
            });
        }
        if let Some(on_presence) = &self.on_presence {
            let on_presence = Arc::clone(on_presence);
            let mut presence = store.presence().subscribe();
            let mut syncs = store.sync_progress().subscribe();
            let mut transfers = store.transfers().subscribe();
            // Weak, so it ends with the store, like the devices listener.
            let weak = Arc::downgrade(&store);
            tokio::spawn(async move {
                loop {
                    let changed = tokio::select! {
                        changed = presence.changed() => changed,
                        changed = syncs.changed() => changed,
                        changed = transfers.changed() => changed,
                    };
                    let (Ok(()), Some(store)) = (changed, weak.upgrade()) else {
                        break;
                    };
                    on_presence(&ConnectedDevices::of(&store));
                }
            });
        }
        Ok(Arc::clone(slot.insert(store)))
    }

    /// The host's TLS identity, created on first use. Chunk 5's invite
    /// carries its pin.
    pub async fn identity(&self) -> Result<Arc<HostIdentity>, HostError> {
        self.ensure_available()?;
        let mut slot = self.identity.lock().await;
        if let Some(identity) = slot.as_ref() {
            return Ok(Arc::clone(identity));
        }
        let dir = self.config.host_dir.clone();
        let identity = tokio::task::spawn_blocking(move || HostIdentity::load_or_create(&dir))
            .await
            .map_err(|e| HostError::other(e.to_string()))??;
        Ok(Arc::clone(slot.insert(Arc::new(identity))))
    }

    /// The device store if it is open or exists on disk. `None` means no
    /// device was ever paired, and nothing is created to say so.
    async fn existing_devices(&self) -> Result<Option<Arc<DeviceStore>>, HostError> {
        if self.devices.lock().await.is_none() && !self.config.host_dir.join(DEVICES_FILE).exists()
        {
            return Ok(None);
        }
        self.devices().await.map(Some)
    }

    /// Paired devices, oldest first. Opening Settings with the host off
    /// creates nothing.
    pub async fn list_devices(&self) -> Result<Vec<PairedDeviceInfo>, HostError> {
        self.ensure_available()?;
        let Some(store) = self.existing_devices().await? else {
            return Ok(Vec::new());
        };
        let devices = tokio::task::spawn_blocking(move || store.list())
            .await
            .map_err(|e| HostError::other(e.to_string()))??;
        Ok(devices.into_iter().map(PairedDeviceInfo::from).collect())
    }

    /// The paired devices connected right now. None while the store isn't
    /// open, which it always is while the host runs.
    pub async fn connected_devices(&self) -> ConnectedDevices {
        match self.devices.lock().await.as_ref() {
            Some(store) => ConnectedDevices::of(store),
            None => ConnectedDevices::default(),
        }
    }

    /// Revokes a device through the shared store, so its token stops working
    /// from its next request. `false` if there was no such device.
    pub async fn revoke_device(&self, device_id: String) -> Result<bool, HostError> {
        self.ensure_available()?;
        let Some(store) = self.existing_devices().await? else {
            return Ok(false);
        };
        Ok(
            tokio::task::spawn_blocking(move || store.revoke(&device_id))
                .await
                .map_err(|e| HostError::other(e.to_string()))??,
        )
    }

    /// A device's download plan and the held set it last reported. `None`
    /// for a device that isn't paired.
    pub async fn download_state(
        &self,
        device_id: String,
    ) -> Result<Option<(DownloadPlan, HeldSet)>, HostError> {
        self.ensure_available()?;
        let Some(store) = self.existing_devices().await? else {
            return Ok(None);
        };
        tokio::task::spawn_blocking(move || {
            let Some(plan) = store.download_plan(&device_id)? else {
                return Ok(None);
            };
            let held = store.held_set(&device_id)?.unwrap_or_default();
            Ok(Some((plan, held)))
        })
        .await
        .map_err(|e| HostError::other(e.to_string()))?
    }

    /// Applies the device page's edits to a device's plan, stamped with this
    /// computer's clock. The device fetches the plan on its next sync.
    /// `false` for a device that isn't paired.
    pub async fn edit_downloads(
        &self,
        device_id: String,
        edits: Vec<PlanEdit>,
    ) -> Result<bool, HostError> {
        self.ensure_available()?;
        let Some(store) = self.existing_devices().await? else {
            return Ok(false);
        };
        let plan = tokio::task::spawn_blocking(move || {
            store.edit_download_plan_as_host(&device_id, &edits)
        })
        .await
        .map_err(|e| HostError::other(e.to_string()))??;
        Ok(plan.is_some())
    }

    async fn reconcile(&self, restart: bool) -> HostStatus {
        // Whatever the settings say: they may come from a build that had it.
        if !self.available {
            return disabled_status();
        }
        let mut running = self.running.lock().await;
        let wanted = self.settings.wanted();
        if let Some(current) = running.as_ref() {
            let unchanged = current.library_root == wanted.library_root
                && wanted.port.is_none_or(|port| port == current.port);
            if wanted.enabled && unchanged && !restart {
                let status = running_status(current);
                return self.publish(status);
            }
        }
        if let Some(current) = running.take() {
            self.drain(current).await;
        }
        if !wanted.enabled {
            self.window.close();
            return self.publish(HostStatus {
                enabled: false,
                port: wanted.port,
                ..HostStatus::default()
            });
        }
        match self.start(&wanted).await {
            Ok(started) => {
                self.listening_v6.store(started.v6, Ordering::Relaxed);
                let status = running_status(&started);
                *running = Some(started);
                self.publish(status)
            }
            Err(error) => {
                eprintln!("library host didn't start: {error:?}");
                self.window.close();
                self.publish(HostStatus {
                    enabled: true,
                    port: wanted.port,
                    error: Some(error),
                    ..HostStatus::default()
                })
            }
        }
    }

    async fn start(&self, wanted: &HostWanted) -> Result<Running, HostError> {
        // A new server starts with the window closed, whatever opened it
        // since the last stop.
        self.window.close();
        self.config
            .serve
            .validate()
            .map_err(|e| HostError::other(e.to_string()))?;
        let identity = self.identity().await?;
        let tls = identity.server_config()?;
        let devices = self.devices().await?;

        let db = settings::database_path_for_root(&wanted.library_root);
        if !db.is_file() {
            return Err(HostError::LibraryMissing {
                path: db.display().to_string(),
            });
        }
        let library = SqliteHostLibrary::open(&db, &wanted.library_root)
            .await
            .map_err(|e| HostError::other(format!("{}: {e}", db.display())))?
            .with_private_dirs(self.config.private_dirs.clone());
        let library = match &self.listen_log {
            Some(log) => library.with_listen_log(Arc::clone(log)),
            None => library,
        };
        std::fs::create_dir_all(&self.config.cache_dir)
            .map_err(|e| HostError::other(format!("{}: {e}", self.config.cache_dir.display())))?;

        let listener = bind_host_port(wanted.port, self.config.default_port)?;
        let v6 = listener.has_v6();
        let local = listener
            .v4
            .local_addr()
            .map_err(|e| HostError::other(e.to_string()))?;
        if wanted.port != Some(local.port()) {
            if let Err(e) = self.settings.save_port(local.port()) {
                eprintln!("library host: couldn't save port {}: {e}", local.port());
            }
        }

        let pairing = Pairing {
            window: Arc::clone(&self.window),
            devices: Arc::clone(&devices),
            confirm: Arc::clone(&self.confirm),
            host_name: self.config.host_name.clone(),
        };
        let api = HostApi::new(
            library,
            DeviceAuth::new(devices),
            self.config.cache_dir.clone(),
        )
        .with_pairing(pairing);
        let api = match &self.customization {
            Some(source) => {
                let source = Arc::clone(source);
                let refreshed = Arc::clone(&source);
                tokio::task::spawn_blocking(move || refreshed.refresh())
                    .await
                    .map_err(|e| HostError::other(e.to_string()))?;
                api.with_customization(customization::SharedCustomization(source))
            }
            None => api,
        };
        let (shutdown, stop) = oneshot::channel::<()>();
        let serve = self.config.serve.clone();
        let task = tokio::spawn(async move {
            let stop = async {
                let _ = stop.await;
            };
            if let Err(e) = serve_tls(listener, tls, router(api), serve, stop).await {
                eprintln!("library host: {e}");
            }
        });
        let advertising = self.advertiser.as_ref().and_then(|advertiser| {
            advertiser.start(&Advertisement {
                name: self.config.host_name.clone(),
                port: local.port(),
                spki_sha256: identity.spki_sha256(),
                v6,
            })
        });
        Ok(Running {
            library_root: wanted.library_root.clone(),
            port: local.port(),
            v6,
            shutdown,
            task,
            advertising,
        })
    }

    /// Stops `current` within [`stop_bound`](Self::stop_bound). The port
    /// is free once this returns.
    async fn drain(&self, mut current: Running) {
        self.window.close();
        let deadline = tokio::time::Instant::now() + self.stop_bound();
        // The goodbye goes out while connections drain, within the same bound.
        let goodbye = current
            .advertising
            .take()
            .map(|advertising| tokio::task::spawn_blocking(move || advertising.stop()));
        let _ = current.shutdown.send(());
        if tokio::time::timeout_at(deadline, &mut current.task)
            .await
            .is_err()
        {
            current.task.abort();
        }
        if let Some(goodbye) = goodbye {
            let _ = tokio::time::timeout_at(deadline, goodbye).await;
        }
        // Nothing is connected to a stopped host, whatever was in flight.
        if let Some(store) = self.devices.lock().await.as_ref() {
            store.presence().clear();
        }
    }

    fn publish(&self, status: HostStatus) -> HostStatus {
        *self.status.lock().unwrap() = status.clone();
        (self.on_status)(&status);
        status
    }

    #[cfg(test)]
    async fn serving(&self) -> Option<(PathBuf, u16)> {
        self.running
            .lock()
            .await
            .as_ref()
            .map(|r| (r.library_root.clone(), r.port))
    }
}

/// The status of a host this build leaves out. Never published.
fn disabled_status() -> HostStatus {
    HostStatus {
        error: Some(HostError::Disabled),
        ..HostStatus::default()
    }
}

fn running_status(running: &Running) -> HostStatus {
    HostStatus {
        enabled: true,
        running: true,
        port: Some(running.port),
        addresses: lan_addresses(running.v6),
        error: None,
    }
}

/// A listener on `saved`, or for a first start the default port, the next
/// few after it, or any the OS picks. A saved port that's taken is an error:
/// paired devices look for the host there.
fn bind_host_port(saved: Option<u16>, default: u16) -> Result<LanListener, HostError> {
    let port_error = |port: u16, e: io::Error| {
        if e.kind() == io::ErrorKind::AddrInUse {
            HostError::PortInUse { port }
        } else {
            HostError::other(format!("port {port}: {e}"))
        }
    };
    if let Some(port) = saved {
        return LanListener::bind(port).map_err(|e| port_error(port, e));
    }
    for port in (0..=FALLBACK_PORTS).filter_map(|i| default.checked_add(i)) {
        match LanListener::bind(port) {
            Ok(listener) => return Ok(listener),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(port_error(port, e)),
        }
    }
    LanListener::bind(0).map_err(|e| port_error(0, e))
}

/// The host's port on every address: an IPv4 socket, and an IPv6 one where
/// the system has IPv6, served as one listener. Any peer may connect; none
/// is trusted for where it comes from.
///
/// Two sockets rather than one dual-stack socket: on macOS a dual-stack
/// bind succeeds while another program holds the port on IPv4, which would
/// leave IPv4 devices talking to that program.
struct LanListener {
    v4: TcpListener,
    v6: Option<TcpListener>,
}

impl LanListener {
    /// Binds `port` on both families, or any free port for 0. Either one
    /// taken is `AddrInUse`.
    fn bind(port: u16) -> io::Result<Self> {
        let v4 = listen(Domain::IPV4, SocketAddr::from(([0, 0, 0, 0], port)))?;
        let port = v4.local_addr()?.port();
        let v6 = match listen(
            Domain::IPV6,
            SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)),
        ) {
            Ok(v6) => Some(v6),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => return Err(e),
            // No IPv6 here: serve IPv4 alone.
            Err(_) => None,
        };
        Ok(LanListener { v4, v6 })
    }

    fn has_v6(&self) -> bool {
        self.v6.is_some()
    }
}

fn listen(domain: Domain, addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    if domain == Domain::IPV6 {
        socket.set_only_v6(true)?;
    }
    // Rebinding right after a stop, past connections in TIME_WAIT, needs
    // SO_REUSEADDR on Unix. On Windows it would let another program take the
    // port, so it stays off there.
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(128)?;
    TcpListener::from_std(socket.into())
}

impl axum::serve::Listener for LanListener {
    type Io = tokio::net::TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        // Each accept retries its own errors and is cancel-safe.
        match &mut self.v6 {
            Some(v6) => tokio::select! {
                accepted = axum::serve::Listener::accept(&mut self.v4) => accepted,
                accepted = axum::serve::Listener::accept(v6) => accepted,
            },
            None => axum::serve::Listener::accept(&mut self.v4).await,
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.v4.local_addr()
    }
}

/// This machine's addresses a device on the LAN can reach, read from the
/// OS: see [`pick_lan_addresses`].
fn lan_addresses(v6: bool) -> Vec<String> {
    pick_lan_addresses(v6, &lan::system_interface_addresses())
}

/// The addresses Settings shows and codes list, from `interfaces`: those
/// host-api's one filter keeps ([`lan::lan_addresses`]: never
/// loopback, link-local, a tunnel's or a VPN's), IPv4 first, then
/// unique-local and global IPv6, at most [`MAX_ADDRESSES`]. IPv6 only when
/// the listener has it.
fn pick_lan_addresses(v6: bool, interfaces: &[InterfaceAddress]) -> Vec<String> {
    let mut listen = vec![IpAddr::V4(Ipv4Addr::UNSPECIFIED)];
    if v6 {
        listen.push(IpAddr::V6(Ipv6Addr::UNSPECIFIED));
    }
    let mut addresses = lan::lan_addresses(&listen, interfaces);
    addresses.sort_by_key(|ip| match ip {
        IpAddr::V4(_) => 0,
        IpAddr::V6(v6) if (v6.segments()[0] & 0xfe00) == 0xfc00 => 1,
        IpAddr::V6(_) => 2,
    });
    addresses.truncate(MAX_ADDRESSES);
    addresses.iter().map(IpAddr::to_string).collect()
}

fn is_lan_address(ip: &IpAddr) -> bool {
    lan::is_lan_address(ip)
}

/// The host's settings in `settings.json`, with the library from the
/// library settings.
struct AppHostSettings(AppHandle);

impl HostSettings for AppHostSettings {
    fn wanted(&self) -> HostWanted {
        let host = settings::read_settings(&self.0).library_host;
        let library = settings::resolved_library_settings(&self.0);
        HostWanted {
            enabled: host.enabled,
            port: host.port,
            library_root: PathBuf::from(library.library_root),
        }
    }

    fn save_port(&self, port: u16) -> Result<(), String> {
        let mut stored = settings::read_settings(&self.0);
        stored.library_host.port = Some(port);
        settings::write_settings(&self.0, &stored)
    }
}

/// Sets up the host as app state and starts it if it's switched on and
/// this build ships devices ([`devices_available`]).
pub fn init(app: &AppHandle) -> Result<(), String> {
    let available = devices_available();
    let paths = app.path();
    let app_data = settings::app_data_dir(app)?;
    let cache = paths
        .app_cache_dir()
        .map_err(|e| format!("failed to resolve app cache directory: {e}"))?;
    // The app's own folders, the host's key and paired devices among them.
    let mut private_dirs = vec![app_data.clone(), cache.clone()];
    for dir in [paths.app_local_data_dir(), paths.app_config_dir()]
        .into_iter()
        .flatten()
    {
        if !private_dirs.contains(&dir) {
            private_dirs.push(dir);
        }
    }
    let config = HostConfig {
        host_dir: app_data.join(HOST_DIR_NAME),
        cache_dir: cache.join(CACHE_DIR_NAME),
        private_dirs,
        host_name: computer_name(),
        local_name: local_name(),
        default_port: DEFAULT_PORT,
        serve: ServeConfig {
            drain_timeout: DRAIN_TIMEOUT,
            ..ServeConfig::default()
        },
    };
    let emitter = app.clone();
    // The pairing window uses the default config, so its confirm timeout
    // is the default one too.
    let confirm = ConfirmBridge::new(PairingConfig::default().confirm_timeout, move |request| {
        let _ = emitter.emit(PAIRING_REQUEST_EVENT, request);
    });
    let emitter = app.clone();
    let host = Arc::new(
        LibraryHost::new(
            config,
            AppHostSettings(app.clone()),
            confirm.clone(),
            move |status| {
                let _ = emitter.emit(STATUS_EVENT, status);
            },
        )
        .with_availability(available)
        .with_advertiser(advertise::Bonjour)
        .with_customization(customization::DesktopCustomization::new({
            let app = app.clone();
            move || customization::app_active_items(&app)
        }))
        .with_listen_log(listens::AppListenLog(app.clone()))
        .with_devices_listener({
            let emitter = app.clone();
            move || {
                let _ = emitter.emit(DEVICES_EVENT, ());
            }
        })
        .with_presence_listener({
            let emitter = app.clone();
            move |connected| {
                let _ = emitter.emit(PRESENCE_EVENT, connected);
            }
        })
        .with_downloads_listener({
            let emitter = app.clone();
            move || {
                let _ = emitter.emit(DOWNLOADS_EVENT, ());
            }
        }),
    );
    let emitter = app.clone();
    add_device::forward_window_events(host.pairing_window(), move |event| {
        let _ = emitter.emit(PAIRING_EVENT, event);
    });
    app.manage(confirm);
    app.manage(Arc::clone(&host));
    // Managed either way, so the commands can say why they refuse.
    if host.is_available() {
        tauri::async_runtime::spawn(async move {
            host.apply().await;
        });
    }
    Ok(())
}

/// Tells devices of a change to the active theme or visualizer, or to any
/// installed item, once it is resolved. Does nothing when the host isn't set
/// up or this build doesn't ship devices.
pub fn customization_changed(app: &AppHandle) {
    if let Ok(host) = host(app) {
        host.refresh_customization();
    }
}

/// The managed host, or [`HostError::Disabled`] when this build doesn't ship
/// devices (or the host couldn't be set up at launch).
pub fn host(app: &AppHandle) -> Result<Arc<LibraryHost>, HostError> {
    let host = app
        .try_state::<Arc<LibraryHost>>()
        .ok_or(HostError::Disabled)?;
    host.ensure_available()?;
    Ok(Arc::clone(&host))
}

/// Whether Settings › Devices should show: this build ships devices and the
/// host was set up.
pub fn is_available(app: &AppHandle) -> bool {
    host(app).is_ok()
}

/// Stops the host before the Spiral folder moves, waiting at most
/// [`LibraryHost::stop_bound`]. Call [`restart_after_library_change`]
/// after it, whether the move worked or not.
pub fn stop_before_library_change(app: &AppHandle) {
    if let Some(host) = app.try_state::<Arc<LibraryHost>>() {
        host.stop_blocking();
    }
}

/// Starts the host again on the library the settings name now.
pub fn restart_after_library_change(app: &AppHandle) {
    if let Some(host) = app.try_state::<Arc<LibraryHost>>() {
        let host = Arc::clone(&host);
        tauri::async_runtime::spawn(async move {
            host.restart().await;
        });
    }
}

/// Drains the host as the app quits, within [`LibraryHost::stop_bound`].
pub fn shutdown_on_exit(app: &AppHandle) {
    if let Some(host) = app.try_state::<Arc<LibraryHost>>() {
        if !host.stop_blocking() {
            eprintln!("library host: quitting before the drain finished");
        }
    }
}

/// The name devices are told the host goes by: the computer's name.
pub(crate) fn computer_name() -> String {
    #[cfg(target_os = "macos")]
    {
        // The name in System Settings › General › Sharing, such as "Studio Mac".
        if let Ok(output) = std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", "ComputerName"])
            .output()
        {
            if let Some(name) = clean_computer_name(&String::from_utf8_lossy(&output.stdout)) {
                return name;
            }
        }
    }
    #[cfg(windows)]
    if let Some(name) = std::env::var("COMPUTERNAME")
        .ok()
        .and_then(|n| clean_computer_name(&n))
    {
        return name;
    }
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length; gethostname writes at
        // most that many bytes.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            if let Some(name) = clean_computer_name(&String::from_utf8_lossy(&buf[..end])) {
                return name;
            }
        }
    }
    "Spiral".to_string()
}

/// The name this computer's multicast DNS responder answers to, if it has
/// one Spiral can tell: macOS's Local Hostname, or on Linux and the other
/// Unixes the host name's first label, which avahi-daemon publishes even
/// though Spiral doesn't advertise there. `None` on Windows, where Bonjour
/// advertising already covers it, and for a name that isn't one DNS label.
fn local_name() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        // System Settings › General › Sharing › Local hostname.
        let output = std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", "LocalHostName"])
            .output()
            .ok()?;
        local_name_from(&String::from_utf8_lossy(&output.stdout))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut buf = [0u8; 256];
        // SAFETY: as in `computer_name`.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        local_name_from(&String::from_utf8_lossy(&buf[..end]))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// `<label>.local` from a host name's first label, if it is a valid one.
#[cfg(any(unix, test))]
fn local_name_from(raw: &str) -> Option<String> {
    let label = raw.trim().split('.').next()?;
    spiral_sync::local_host_name(label)
}

fn clean_computer_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    let name = name.strip_suffix(".local").unwrap_or(name).trim();
    (!name.is_empty()).then(|| name.chars().take(64).collect())
}

mod advertise;

#[cfg(test)]
mod tests;
