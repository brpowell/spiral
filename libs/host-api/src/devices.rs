//! Paired devices and their tokens.
//!
//! [`DeviceStore`] keeps the paired devices in `devices.db`, next to the host
//! identity and never in the Spiral folder. For each device it stores an id,
//! the name it paired with, the SHA-256 of its token, when it paired and
//! was last seen, and the install id the device sent, if any. A device that
//! pairs again with the same install id replaces its old pairing, keeping
//! its id and its offline downloads. The token itself is handed to the
//! device once, when it pairs, and never stored: a copy of the file can't be
//! used to sign in.
//!
//! For offline downloads it also keeps each device's
//! [`DownloadPlan`](spiral_sync::DownloadPlan) and the
//! [`HeldSet`](spiral_sync::HeldSet) it last reported (see
//! [`DeviceStore::download_plan`]).
//!
//! [`DeviceAuth`] checks bearer tokens against the store. It looks hashes up
//! in an index the store keeps in memory, in step with every write, so a
//! request never waits on SQLite and a revoke holds from the very next
//! request.
//!
//! Each store also keeps a [`DevicePresence`]: which of its devices are
//! connected right now. Every token that authenticates touches its device
//! there, and a revoke drops it at once.

use crate::auth::{AuthFuture, AuthedDevice, Authenticator};
use crate::presence::DevicePresence;
use crate::private_files::{
    check_folder, create_private_dir, create_private_file, open_private_file, FileError,
};
use crate::sync_progress::SyncProgress;
use crate::transfers::Transfers;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use spiral_sync::{Capabilities, CustomizationStatus, DeviceInstallId, DeviceShape};
use std::collections::HashMap;
use std::fmt;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

/// The database [`DeviceStore::open`] uses.
pub const DEVICES_FILE: &str = "devices.db";

/// The schema version this build writes, in `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 6;

/// `install_id` is the id a device sends when it pairs, so it can pair
/// again in place.
const SCHEMA: &str = "
CREATE TABLE devices (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    token_sha256 BLOB NOT NULL UNIQUE CHECK (length(token_sha256) = 32),
    created_at_ms INTEGER NOT NULL,
    last_seen_at_ms INTEGER,
    install_id TEXT,
    last_synced_at_ms INTEGER,
    last_synced_rev INTEGER,
    supports_downloads INTEGER NOT NULL DEFAULT 0,
    free_bytes INTEGER,
    total_bytes INTEGER,
    shape TEXT,
    capabilities TEXT,
    customization_status TEXT
);
CREATE UNIQUE INDEX devices_install_id ON devices (install_id)
    WHERE install_id IS NOT NULL;
";

/// Offline downloads, keyed by device id. A device's rows go with it on a
/// revoke, and stay when it pairs again (it keeps its id).
///
/// `download_plans` holds a plan's switch and clear times, `plan_tracks` its
/// per-track overrides, and `held_tracks` the held set the device last
/// reported. A device without a `download_plans` row has the default plan.
const DOWNLOADS_SCHEMA: &str = "
CREATE TABLE download_plans (
    device_id TEXT PRIMARY KEY NOT NULL,
    auto INTEGER NOT NULL,
    auto_at_ms INTEGER NOT NULL,
    pins_cleared_at_ms INTEGER NOT NULL,
    exclusions_cleared_at_ms INTEGER NOT NULL
);
CREATE TABLE plan_tracks (
    device_id TEXT NOT NULL,
    track_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pinned', 'excluded')),
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (device_id, track_id)
) WITHOUT ROWID;
CREATE TABLE held_tracks (
    device_id TEXT NOT NULL,
    track_id TEXT NOT NULL,
    audio_version TEXT NOT NULL,
    PRIMARY KEY (device_id, track_id)
) WITHOUT ROWID;
";

/// Version 1 to 2: when each device last synced, and to which rev.
const MIGRATE_1_TO_2: &str = "
ALTER TABLE devices ADD COLUMN last_synced_at_ms INTEGER;
ALTER TABLE devices ADD COLUMN last_synced_rev INTEGER;
";

/// Version 2 to 3: what each device's hello says about downloads, and the
/// download tables ([`DOWNLOADS_SCHEMA`]).
const MIGRATE_2_TO_3: &str = "
ALTER TABLE devices ADD COLUMN supports_downloads INTEGER NOT NULL DEFAULT 0;
ALTER TABLE devices ADD COLUMN free_bytes INTEGER;
";

/// Version 3 to 4: the size of each device's storage, as its hello says.
const MIGRATE_3_TO_4: &str = "
ALTER TABLE devices ADD COLUMN total_bytes INTEGER;
";

/// Version 4 to 5: what each device looks like, as its hello says, in JSON.
const MIGRATE_4_TO_5: &str = "
ALTER TABLE devices ADD COLUMN shape TEXT;
";

/// Version 5 to 6: what each device can render, as its hello says, and how
/// showing its customization last went, as it reports; both in JSON.
const MIGRATE_5_TO_6: &str = "
ALTER TABLE devices ADD COLUMN capabilities TEXT;
ALTER TABLE devices ADD COLUMN customization_status TEXT;
";

/// How stale a device's stored last-seen time may get. Requests within
/// this of the last write don't write again.
const LAST_SEEN_EVERY: Duration = Duration::from_secs(60);

/// How stale a device's stored last-synced time may get while its rev stays
/// the same. A new rev is stored at once.
const LAST_SYNCED_EVERY: Duration = Duration::from_secs(60);

/// A paired device as the host lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDevice {
    pub id: String,
    /// The name it paired with, cleaned by
    /// [`clean_device_name`](spiral_sync::clean_device_name).
    pub name: String,
    /// When it paired, in Unix milliseconds.
    pub created_at_ms: i64,
    /// Its last authenticated request, in Unix milliseconds, to within
    /// a minute. Starts at the pairing time. `None` only for a device
    /// paired by an older build that never connected after.
    pub last_seen_at_ms: Option<i64>,
    /// When it last said it holds the library up to
    /// [`last_synced_rev`](Self::last_synced_rev), in Unix milliseconds, to
    /// within a minute. `None` until it syncs after pairing (see
    /// [`DeviceStore::synced`]).
    pub last_synced_at_ms: Option<i64>,
    /// The rev it holds the library up to, as of
    /// [`last_synced_at_ms`](Self::last_synced_at_ms).
    pub last_synced_rev: Option<u64>,
    /// Its last hello said it can store tracks for offline playback. False
    /// until it says so, and again after it pairs again.
    pub supports_downloads: bool,
    /// Free space for downloads its last hello reported, in bytes.
    pub free_bytes: Option<u64>,
    /// The size of its storage its last hello reported, in bytes.
    pub total_bytes: Option<u64>,
    /// What its last hello said it looks like.
    pub shape: Option<DeviceShape>,
    /// The customization kinds and fonts its last hello said it renders.
    pub capabilities: Option<Capabilities>,
    /// How showing its customization last went, as it reported.
    pub customization_status: Option<CustomizationStatus>,
}

/// A device just added, with its token. The token exists only here: hand it
/// to the device and drop it.
pub struct IssuedDevice {
    pub device: PairedDevice,
    pub token: String,
    /// It replaced the pairing its install id already had, keeping that
    /// pairing's id. The old token no longer works.
    pub replaced: bool,
}

impl fmt::Debug for IssuedDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedDevice")
            .field("device", &self.device)
            .field("replaced", &self.replaced)
            .finish_non_exhaustive()
    }
}

/// Why the device store couldn't be opened or written.
#[derive(Debug)]
pub enum DeviceStoreError {
    /// Creating or opening the file or its folder failed.
    Io { path: PathBuf, source: io::Error },
    /// The file or its folder could be changed by someone else. Nothing was
    /// changed; `reason` says how to fix it.
    Insecure { path: PathBuf, reason: String },
    /// The database was written by a newer build.
    NewerSchema { path: PathBuf, version: i64 },
    /// SQLite failed.
    Database(rusqlite::Error),
    /// The system has no randomness to make a token with.
    Random,
    /// Another `DeviceStore` has the file open, in this process or another.
    InUse { path: PathBuf },
}

impl fmt::Display for DeviceStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeviceStoreError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            DeviceStoreError::Insecure { path, reason } => write!(
                f,
                "refusing the paired devices at {}: {reason}",
                path.display()
            ),
            DeviceStoreError::NewerSchema { path, version } => write!(
                f,
                "{} was written by a newer version of Spiral (schema {version})",
                path.display()
            ),
            DeviceStoreError::Database(e) => write!(f, "paired devices database: {e}"),
            DeviceStoreError::Random => f.write_str("the system random number generator failed"),
            DeviceStoreError::InUse { path } => write!(
                f,
                "{} is already open in another device store; a host keeps one and shares it",
                path.display()
            ),
        }
    }
}

impl std::error::Error for DeviceStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DeviceStoreError::Io { source, .. } => Some(source),
            DeviceStoreError::Database(e) => Some(e),
            _ => None,
        }
    }
}

impl From<FileError> for DeviceStoreError {
    fn from(e: FileError) -> Self {
        match e {
            FileError::Io { path, source } => DeviceStoreError::Io { path, source },
            FileError::Insecure { path, reason } => DeviceStoreError::Insecure { path, reason },
        }
    }
}

impl From<rusqlite::Error> for DeviceStoreError {
    fn from(e: rusqlite::Error) -> Self {
        DeviceStoreError::Database(e)
    }
}

/// The SHA-256 of a token, as the store keys devices by it.
///
/// A token is 256 random bits, so a plain hash is enough: there is nothing
/// to brute-force that a slow hash would protect.
pub fn token_sha256(token: &str) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, token.as_bytes());
    digest.as_ref().try_into().expect("SHA-256 is 32 bytes")
}

/// What the index holds per token hash.
struct Indexed {
    device_id: String,
    /// The last-seen time last written, or `None`.
    last_seen_at_ms: Option<i64>,
}

/// What [`DeviceStore::rename_if`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Renamed {
    /// The device already had that name (or that name, numbered).
    Unchanged(String),
    /// It has this name now.
    Changed(String),
    /// The name would have changed, but the caller didn't allow it.
    Held,
}

/// The paired devices in `devices.db`. Every method is synchronous and
/// may touch the disk, except [`device_for_token_hash`]
/// (Self::device_for_token_hash), which reads only memory. From async code,
/// call the others on a blocking thread.
///
/// A host opens one `DeviceStore` and shares it, in an `Arc`, between the
/// server ([`DeviceAuth`], [`Pairing`](crate::Pairing)) and its UI (list and
/// revoke). Each store keeps its own index of tokens, so two would drift
/// apart: a token revoked through one would still work through the other.
/// While a store is open, a second open of the same file, in this process
/// or another, fails with [`DeviceStoreError::InUse`].
pub struct DeviceStore {
    path: PathBuf,
    conn: Mutex<Connection>,
    /// Token hash to device, for every row in `devices`. Changed only while
    /// `conn` is locked, right after the row it mirrors.
    index: Mutex<HashMap<[u8; 32], Indexed>>,
    random: SystemRandom,
    /// Bumped after every device added or removed (see
    /// [`subscribe`](Self::subscribe)).
    changes: watch::Sender<u64>,
    /// The devices connected now. Touched under the `index` lock, as a
    /// revoke drops devices from it, so a revoked device never comes back.
    presence: DevicePresence,
    sync_progress: SyncProgress,
    transfers: Transfers,
    /// Device id to the last-synced time and rev last written, for devices
    /// that synced since the store opened.
    synced: Mutex<HashMap<String, (i64, u64)>>,
    /// Bumped after every change to a download plan or held set (see
    /// [`subscribe_downloads`](Self::subscribe_downloads)).
    pub(crate) download_changes: watch::Sender<u64>,
    /// How many times the host has edited each device's download plan since
    /// the store opened, for its live channel to tell it.
    pub(crate) plan_edits: watch::Sender<HashMap<String, u64>>,
    /// The exclusive lock on [`lock_path`], held while the store is open.
    /// Last, so the database closes before the lock is let go.
    _lock: File,
}

impl fmt::Debug for DeviceStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl DeviceStore {
    /// Opens [`DEVICES_FILE`] in `dir`, creating both if needed. Use the
    /// folder that holds the host identity.
    pub fn open(dir: &Path) -> Result<Self, DeviceStoreError> {
        Self::open_file(&dir.join(DEVICES_FILE))
    }

    /// Opens the database at `path`, creating it and its folder if needed.
    ///
    /// The file and its folder get the same checks as the host identity
    /// key: on Unix the folder must be the current user's and writable only
    /// by them, and the file a regular file (not a symlink) of theirs with
    /// mode 0600. A new file is created 0600, and SQLite gives its journal
    /// the same mode. Anything that fails a check is an error and is left
    /// as it is.
    pub fn open_file(path: &Path) -> Result<Self, DeviceStoreError> {
        let dir = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        create_private_dir(dir)?;
        check_folder(dir)?;
        let lock = lock_store(path)?;
        create_private_file(path)?;
        // Checked, then opened by SQLite without following a symlink.
        open_private_file(path)?.ok_or_else(|| DeviceStoreError::Io {
            path: path.to_path_buf(),
            source: io::ErrorKind::NotFound.into(),
        })?;
        // SQLite's no-follow refuses a symlink anywhere in the path, so it
        // gets the folder resolved (the folder passed its checks above).
        let file_name = path.file_name().ok_or_else(|| DeviceStoreError::Io {
            path: path.to_path_buf(),
            source: io::ErrorKind::InvalidInput.into(),
        })?;
        let resolved = std::fs::canonicalize(dir)
            .map_err(|source| DeviceStoreError::Io {
                path: dir.to_path_buf(),
                source,
            })?
            .join(file_name);
        let conn = Connection::open_with_flags(
            &resolved,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(Duration::from_secs(5))?;
        migrate(&conn, path)?;
        let index = load_index(&conn)?;
        Ok(DeviceStore {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
            index: Mutex::new(index),
            random: SystemRandom::new(),
            changes: watch::Sender::new(0),
            presence: DevicePresence::default(),
            sync_progress: SyncProgress::default(),
            transfers: Transfers::default(),
            synced: Mutex::new(HashMap::new()),
            download_changes: watch::Sender::new(0),
            plan_edits: watch::Sender::new(HashMap::new()),
            _lock: lock,
        })
    }

    /// The database file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Adds a device named `name` with a new id and a new 256-bit token,
    /// and returns both. The caller cleans the name first, with
    /// [`clean_device_name`](spiral_sync::clean_device_name). If a paired
    /// device already goes by that name, the new one is numbered: `iPhone
    /// (2)` ([`unique_device_name`](spiral_sync::unique_device_name)). The
    /// token works as soon as this returns.
    ///
    /// A device that already has a pairing with `install_id` (it paired
    /// before, then forgot this host) replaces it instead: it keeps that
    /// pairing's id, takes the new name and token, and its old token stops
    /// working. Its own old name doesn't count as taken.
    pub fn issue(
        &self,
        name: &str,
        install_id: Option<&DeviceInstallId>,
    ) -> Result<IssuedDevice, DeviceStoreError> {
        let mut bytes = [0u8; 32];
        self.random
            .fill(&mut bytes)
            .map_err(|_| DeviceStoreError::Random)?;
        let token = URL_SAFE_NO_PAD.encode(bytes);
        let hash = token_sha256(&token);
        let created_at_ms = now_ms();
        // Held from reading the names to the write, so two pairings can't
        // pick the same number.
        let conn = self.conn();
        let replacing: Option<(String, Vec<u8>)> = match install_id {
            Some(install_id) => conn
                .query_row(
                    "SELECT id, token_sha256 FROM devices WHERE install_id = ?1",
                    [install_id.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?,
            None => None,
        };
        let taken: Vec<String> = conn
            .prepare("SELECT name FROM devices WHERE id IS NOT ?1")?
            .query_map([replacing.as_ref().map(|(id, _)| id)], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
        // Pairing is the device's first contact, so it was seen then.
        let device = PairedDevice {
            id: match &replacing {
                Some((id, _)) => id.clone(),
                None => uuid::Uuid::now_v7().to_string(),
            },
            name: spiral_sync::unique_device_name(name, &taken),
            created_at_ms,
            last_seen_at_ms: Some(created_at_ms),
            last_synced_at_ms: None,
            last_synced_rev: None,
            supports_downloads: false,
            free_bytes: None,
            total_bytes: None,
            shape: None,
            capabilities: None,
            customization_status: None,
        };
        let install_id = install_id.map(DeviceInstallId::as_str);
        if replacing.is_some() {
            // Same id, so its download plan and held set carry over: the
            // device may still hold files, and an empty plan would delete
            // them. Its next hello says what it supports now.
            conn.execute(
                "UPDATE devices SET name = ?2, token_sha256 = ?3, created_at_ms = ?4, \
                 last_seen_at_ms = ?4, last_synced_at_ms = NULL, last_synced_rev = NULL, \
                 supports_downloads = 0, free_bytes = NULL, total_bytes = NULL, \
                 shape = NULL, capabilities = NULL, customization_status = NULL \
                 WHERE id = ?1",
                params![device.id, device.name, &hash[..], device.created_at_ms],
            )?;
        } else {
            conn.execute(
                "INSERT INTO devices \
                 (id, name, token_sha256, created_at_ms, last_seen_at_ms, install_id) \
                 VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
                params![
                    device.id,
                    device.name,
                    &hash[..],
                    device.created_at_ms,
                    install_id
                ],
            )?;
        }
        let mut index = self.index();
        if let Some((_, old_hash)) = &replacing {
            match <[u8; 32]>::try_from(old_hash.as_slice()) {
                Ok(old_hash) => {
                    index.remove(&old_hash);
                }
                // The CHECK constraint rules this out; drop by id regardless.
                Err(_) => index.retain(|_, entry| entry.device_id != device.id),
            }
            // Whatever the old token opened, such as a live channel, ends.
            self.presence.gone(&device.id);
        }
        index.insert(
            hash,
            Indexed {
                device_id: device.id.clone(),
                last_seen_at_ms: Some(created_at_ms),
            },
        );
        drop(index);
        // A new pairing hasn't synced yet.
        self.synced_times().remove(&device.id);
        drop(conn);
        self.changed();
        Ok(IssuedDevice {
            device,
            token,
            replaced: replacing.is_some(),
        })
    }

    /// Takes `name` as the device's name now: what it said about itself on
    /// connecting. The caller cleans it first. Numbered against the other
    /// devices like a new one's, except that a name it already has stays put:
    /// a device listed as `iPhone (3)` that says `iPhone` keeps its number
    /// while no other device has it, instead of moving to a lower one.
    ///
    /// `None` if there is no such device; otherwise the name it now has.
    /// Only an actual change counts as a change for [`subscribe`](Self::subscribe).
    pub fn rename(&self, device_id: &str, name: &str) -> Result<Option<String>, DeviceStoreError> {
        Ok(self
            .rename_if(device_id, name, || true)?
            .map(|renamed| match renamed {
                Renamed::Unchanged(name) | Renamed::Changed(name) => name,
                Renamed::Held => unreachable!("every change is allowed"),
            }))
    }

    /// [`rename`](Self::rename), but an actual change is made only if
    /// `allow` says so. It is asked under the store's lock, only when the
    /// name would change, so a caller can rate-limit changes without
    /// charging a device for sending the name it already has.
    pub fn rename_if(
        &self,
        device_id: &str,
        name: &str,
        allow: impl FnOnce() -> bool,
    ) -> Result<Option<Renamed>, DeviceStoreError> {
        let conn = self.conn();
        let current: Option<String> = conn
            .query_row(
                "SELECT name FROM devices WHERE id = ?1",
                [device_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(current) = current else {
            return Ok(None);
        };
        let others: Vec<String> = conn
            .prepare("SELECT name FROM devices WHERE id IS NOT ?1")?
            .query_map([device_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let others: Vec<&str> = others.iter().map(String::as_str).collect();
        let free = !others
            .iter()
            .any(|other| spiral_sync::same_device_name(other, &current));
        let next = if free && is_name_or_numbered(&current, name) {
            current.clone()
        } else {
            spiral_sync::unique_device_name(name, &others)
        };
        if next == current {
            return Ok(Some(Renamed::Unchanged(current)));
        }
        if !allow() {
            return Ok(Some(Renamed::Held));
        }
        conn.execute(
            "UPDATE devices SET name = ?2 WHERE id = ?1",
            params![device_id, next],
        )?;
        drop(conn);
        self.changed();
        Ok(Some(Renamed::Changed(next)))
    }

    /// Every paired device, oldest first. Last-seen and last-synced times
    /// can lag by up to a minute.
    pub fn list(&self) -> Result<Vec<PairedDevice>, DeviceStoreError> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id, name, created_at_ms, last_seen_at_ms, last_synced_at_ms, \
             last_synced_rev, supports_downloads, free_bytes, total_bytes, shape, \
             capabilities, customization_status FROM devices ORDER BY created_at_ms, id",
        )?;
        let devices = statement
            .query_map([], |row| {
                Ok(PairedDevice {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    created_at_ms: row.get(2)?,
                    last_seen_at_ms: row.get(3)?,
                    last_synced_at_ms: row.get(4)?,
                    last_synced_rev: row.get(5)?,
                    supports_downloads: row.get(6)?,
                    free_bytes: row.get(7)?,
                    total_bytes: row.get(8)?,
                    shape: json_column(row, 9)?,
                    capabilities: json_column(row, 10)?,
                    customization_status: json_column(row, 11)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(devices)
    }

    /// Removes a device, with its download plan and held set, so its token
    /// stops working from the next request. `false` if there was no such
    /// device.
    pub fn revoke(&self, device_id: &str) -> Result<bool, DeviceStoreError> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let hash: Option<Vec<u8>> = tx
            .query_row(
                "DELETE FROM devices WHERE id = ?1 RETURNING token_sha256",
                [device_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(hash) = hash else {
            return Ok(false);
        };
        for table in ["download_plans", "plan_tracks", "held_tracks"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE device_id = ?1"),
                [device_id],
            )?;
        }
        tx.commit()?;
        let mut index = self.index();
        match <[u8; 32]>::try_from(hash.as_slice()) {
            Ok(hash) => {
                index.remove(&hash);
            }
            // The CHECK constraint rules this out; drop by id regardless.
            Err(_) => index.retain(|_, entry| entry.device_id != device_id),
        }
        self.presence.gone(device_id);
        drop(index);
        self.synced_times().remove(device_id);
        drop(conn);
        self.changed();
        Ok(true)
    }

    /// A count bumped after every device added or removed, whoever did it:
    /// pairing, the host's UI, or a device unpairing itself
    /// (`DELETE /v1/devices/self`). A UI that lists devices reloads the
    /// list when it changes. Last-seen times don't count as changes;
    /// stored syncs do (see [`synced`](Self::synced)).
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Which of this store's devices are connected right now (see
    /// [`DevicePresence`]). The router keeps a device held there for the
    /// life of each request; a host clears it when it stops serving.
    pub fn presence(&self) -> &DevicePresence {
        &self.presence
    }

    /// How far along the devices syncing right now are, as they say on
    /// their live channels.
    pub fn sync_progress(&self) -> &SyncProgress {
        &self.sync_progress
    }

    /// The tracks each device is downloading right now.
    pub fn transfers(&self) -> &Transfers {
        &self.transfers
    }

    /// Stores what a device's hello ([`DeviceHello`](spiral_sync::DeviceHello))
    /// says about downloads and storage. `None` if there is no such device; otherwise
    /// whether anything changed, which counts as a change for
    /// [`subscribe`](Self::subscribe).
    pub fn store_hello(
        &self,
        device_id: &str,
        supports_downloads: bool,
        free_bytes: Option<u64>,
        total_bytes: Option<u64>,
    ) -> Result<Option<bool>, DeviceStoreError> {
        let conn = self.conn();
        let stored = |b: u64| i64::try_from(b).unwrap_or(i64::MAX);
        let hello = (
            supports_downloads,
            free_bytes.map(stored),
            total_bytes.map(stored),
        );
        let current: Option<(bool, Option<i64>, Option<i64>)> = conn
            .query_row(
                "SELECT supports_downloads, free_bytes, total_bytes FROM devices WHERE id = ?1",
                [device_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some(current) = current else {
            return Ok(None);
        };
        if current == hello {
            return Ok(Some(false));
        }
        conn.execute(
            "UPDATE devices SET supports_downloads = ?2, free_bytes = ?3, total_bytes = ?4 \
             WHERE id = ?1",
            params![device_id, hello.0, hello.1, hello.2],
        )?;
        drop(conn);
        self.changed();
        Ok(Some(true))
    }

    /// Stores what a device's hello says it looks like. `false` if that is
    /// what was stored, or there is no such device; a change counts for
    /// [`subscribe`](Self::subscribe).
    pub fn store_shape(
        &self,
        device_id: &str,
        shape: Option<&DeviceShape>,
    ) -> Result<bool, DeviceStoreError> {
        let shape =
            shape.map(|shape| serde_json::to_string(shape).expect("a shape is always valid JSON"));
        let stored = self.conn().execute(
            "UPDATE devices SET shape = ?2 WHERE id = ?1 AND shape IS NOT ?2",
            params![device_id, shape],
        )? > 0;
        if stored {
            self.changed();
        }
        Ok(stored)
    }

    /// Stores what a device's hello says it can render. `false` if that is
    /// what was stored, or there is no such device; a change counts for
    /// [`subscribe`](Self::subscribe).
    pub fn store_capabilities(
        &self,
        device_id: &str,
        capabilities: Option<&Capabilities>,
    ) -> Result<bool, DeviceStoreError> {
        self.store_json(device_id, "capabilities", capabilities)
    }

    /// What a device's last hello said it can render. `None` when there is
    /// no such device or it never said; such a device renders nothing.
    pub fn capabilities(&self, device_id: &str) -> Result<Option<Capabilities>, DeviceStoreError> {
        let json: Option<Option<String>> = self
            .conn()
            .query_row(
                "SELECT capabilities FROM devices WHERE id = ?1",
                [device_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(json
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok()))
    }

    /// Stores how showing its customization went, as a device reports it.
    /// `false` if that is what was stored, or there is no such device; a
    /// change counts for [`subscribe`](Self::subscribe).
    pub fn store_customization_status(
        &self,
        device_id: &str,
        status: &CustomizationStatus,
    ) -> Result<bool, DeviceStoreError> {
        self.store_json(device_id, "customization_status", Some(status))
    }

    /// Stores `value` as JSON in `column` of a device's row. `column` is
    /// one of ours, never input.
    fn store_json<T: serde::Serialize>(
        &self,
        device_id: &str,
        column: &'static str,
        value: Option<&T>,
    ) -> Result<bool, DeviceStoreError> {
        let json = value.map(|value| serde_json::to_string(value).expect("serializes to JSON"));
        let stored = self.conn().execute(
            &format!("UPDATE devices SET {column} = ?2 WHERE id = ?1 AND {column} IS NOT ?2"),
            params![device_id, json],
        )? > 0;
        if stored {
            self.changed();
        }
        Ok(stored)
    }

    pub(crate) fn changed(&self) {
        self.changes
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// The device whose token hashes to `hash`, from memory.
    pub fn device_for_token_hash(&self, hash: &[u8; 32]) -> Option<String> {
        self.index().get(hash).map(|entry| entry.device_id.clone())
    }

    /// Like [`device_for_token_hash`](Self::device_for_token_hash), and
    /// notes that the device was seen at `now_ms`, touching it in
    /// [`presence`](Self::presence). Returns the time to store too, when
    /// the stored one is over [`LAST_SEEN_EVERY`] old.
    fn seen(&self, hash: &[u8; 32], now_ms: i64) -> Option<(String, Option<i64>)> {
        let mut index = self.index();
        let entry = index.get_mut(hash)?;
        self.presence.touch(&entry.device_id);
        let due = entry
            .last_seen_at_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= LAST_SEEN_EVERY.as_millis() as i64);
        let write = due.then(|| {
            entry.last_seen_at_ms = Some(now_ms);
            now_ms
        });
        Some((entry.device_id.clone(), write))
    }

    fn store_last_seen(&self, device_id: &str, at_ms: i64) -> Result<(), DeviceStoreError> {
        // A device revoked meanwhile matches no row.
        self.conn().execute(
            "UPDATE devices SET last_seen_at_ms = max(coalesce(last_seen_at_ms, 0), ?2) \
             WHERE id = ?1",
            params![device_id, at_ms],
        )?;
        Ok(())
    }

    /// Notes that `device_id` holds the library up to `rev` as of `now_ms`:
    /// it stored the changes it fetched, or found nothing new
    /// (`PUT /v1/devices/self/sync`). Stores it, counting it as a change
    /// (see [`subscribe`](Self::subscribe)), when the rev is new or the
    /// stored time is over [`LAST_SYNCED_EVERY`] old. Returns whether it
    /// stored it. Blocks on SQLite: call it on a blocking thread.
    pub fn synced(&self, device_id: &str, rev: u64, now_ms: i64) -> Result<bool, DeviceStoreError> {
        let conn = self.conn();
        let mut synced = self.synced_times();
        let due = synced.get(device_id).is_none_or(|&(last_ms, last_rev)| {
            last_rev != rev || last_synced_is_stale(last_ms, now_ms)
        });
        if !due {
            return Ok(false);
        }
        // A device revoked meanwhile matches no row. An older ack landing
        // late doesn't move the time back.
        let stored = conn.execute(
            "UPDATE devices SET last_synced_at_ms = ?2, last_synced_rev = ?3 \
             WHERE id = ?1 AND coalesce(last_synced_at_ms, 0) <= ?2",
            params![device_id, now_ms, rev],
        )? > 0;
        if stored {
            synced.insert(device_id.to_owned(), (now_ms, rev));
        }
        drop(synced);
        drop(conn);
        if stored {
            self.changed();
        }
        Ok(stored)
    }

    /// Notes that `device_id` caught up with its downloads as of `now_ms`
    /// (`PUT /v1/devices/self/downloads`): a sync too, at the rev it last
    /// said it holds. Stored as [`synced`](Self::synced) does while the rev
    /// stays the same, and not at all before the device's first sync.
    pub fn synced_downloads(&self, device_id: &str, now_ms: i64) -> Result<bool, DeviceStoreError> {
        let conn = self.conn();
        let mut synced = self.synced_times();
        if let Some(&(last_ms, _)) = synced.get(device_id) {
            if !last_synced_is_stale(last_ms, now_ms) {
                return Ok(false);
            }
        }
        let rev: Option<u64> = conn
            .query_row(
                "UPDATE devices SET last_synced_at_ms = ?2 \
                 WHERE id = ?1 AND last_synced_at_ms <= ?2 AND last_synced_rev IS NOT NULL \
                 RETURNING last_synced_rev",
                params![device_id, now_ms],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(rev) = rev {
            synced.insert(device_id.to_owned(), (now_ms, rev));
        }
        drop(synced);
        drop(conn);
        if rev.is_some() {
            self.changed();
        }
        Ok(rev.is_some())
    }

    fn synced_times(&self) -> MutexGuard<'_, HashMap<String, (i64, u64)>> {
        self.synced.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn index(&self) -> MutexGuard<'_, HashMap<[u8; 32], Indexed>> {
        self.index.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Whether a last-synced time stored at `last_ms` is old enough to refresh.
fn last_synced_is_stale(last_ms: i64, now_ms: i64) -> bool {
    now_ms.saturating_sub(last_ms) >= LAST_SYNCED_EVERY.as_millis() as i64
}

/// The lock file next to a store's database: `devices.db.lock`.
fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    path.with_file_name(name)
}

/// Takes the store's exclusive lock, on a private lock file next to the
/// database, or fails with [`DeviceStoreError::InUse`] without waiting.
fn lock_store(path: &Path) -> Result<File, DeviceStoreError> {
    let lock_path = lock_path(path);
    create_private_file(&lock_path)?;
    let file = open_private_file(&lock_path)?.ok_or_else(|| DeviceStoreError::Io {
        path: lock_path.clone(),
        source: io::ErrorKind::NotFound.into(),
    })?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(DeviceStoreError::InUse {
            path: path.to_path_buf(),
        }),
        Err(TryLockError::Error(source)) => Err(DeviceStoreError::Io {
            path: lock_path,
            source,
        }),
    }
}

/// Whether `current` is `name` exactly, or `name (n)` as
/// [`unique_device_name`](spiral_sync::unique_device_name) numbers it.
fn is_name_or_numbered(current: &str, name: &str) -> bool {
    if current == name {
        return true;
    }
    let Some((base, number)) = current
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
    else {
        return false;
    };
    base == name && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
}

fn migrate(conn: &Connection, path: &Path) -> Result<(), DeviceStoreError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match version {
        0 => {
            conn.execute_batch(&format!(
                "BEGIN IMMEDIATE; {SCHEMA} {DOWNLOADS_SCHEMA} \
                 PRAGMA user_version = {SCHEMA_VERSION}; COMMIT;"
            ))
            .inspect_err(|_| {
                let _ = conn.execute_batch("ROLLBACK");
            })?;
            Ok(())
        }
        1..=5 => {
            let from_1 = if version == 1 { MIGRATE_1_TO_2 } else { "" };
            let (from_2, downloads) = if version <= 2 {
                (MIGRATE_2_TO_3, DOWNLOADS_SCHEMA)
            } else {
                ("", "")
            };
            let from_3 = if version <= 3 { MIGRATE_3_TO_4 } else { "" };
            let from_4 = if version <= 4 { MIGRATE_4_TO_5 } else { "" };
            conn.execute_batch(&format!(
                "BEGIN IMMEDIATE; {from_1} {from_2} {downloads} {from_3} {from_4} {MIGRATE_5_TO_6} \
                 PRAGMA user_version = {SCHEMA_VERSION}; COMMIT;"
            ))
            .inspect_err(|_| {
                let _ = conn.execute_batch("ROLLBACK");
            })?;
            Ok(())
        }
        SCHEMA_VERSION => Ok(()),
        version => Err(DeviceStoreError::NewerSchema {
            path: path.to_path_buf(),
            version,
        }),
    }
}

fn load_index(conn: &Connection) -> Result<HashMap<[u8; 32], Indexed>, DeviceStoreError> {
    let mut statement = conn.prepare("SELECT token_sha256, id, last_seen_at_ms FROM devices")?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<i64>>(2)?,
        ))
    })?;
    let mut index = HashMap::new();
    for row in rows {
        let (hash, device_id, last_seen_at_ms) = row?;
        let Ok(hash) = <[u8; 32]>::try_from(hash.as_slice()) else {
            continue;
        };
        index.insert(
            hash,
            Indexed {
                device_id,
                last_seen_at_ms,
            },
        );
    }
    Ok(index)
}

/// A JSON column read back, or `None` when it is empty or no longer reads.
fn json_column<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<T>> {
    Ok(row
        .get::<_, Option<String>>(index)?
        .and_then(|json| serde_json::from_str(&json).ok()))
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Accepts the tokens of the devices in a [`DeviceStore`]. A request
/// authenticates as the paired device's id.
///
/// The lookup is a SHA-256 and a hash map read, with no I/O. It touches the
/// device in the store's [`DevicePresence`], and at most once a minute per
/// device stores its last-seen time, on a blocking thread, without holding
/// up the request.
#[derive(Debug, Clone)]
pub struct DeviceAuth {
    store: Arc<DeviceStore>,
}

impl DeviceAuth {
    pub fn new(store: Arc<DeviceStore>) -> Self {
        DeviceAuth { store }
    }
}

impl Authenticator for DeviceAuth {
    fn authenticate<'a>(&'a self, token: &'a str) -> AuthFuture<'a> {
        let found = self.store.seen(&token_sha256(token), now_ms());
        let device = found.map(|(device_id, write)| {
            if let (Some(at_ms), Ok(runtime)) = (write, tokio::runtime::Handle::try_current()) {
                let store = Arc::clone(&self.store);
                let id = device_id.clone();
                runtime.spawn_blocking(move || {
                    if let Err(e) = store.store_last_seen(&id, at_ms) {
                        tracing::debug!(error = %e, "couldn't store a device's last-seen time");
                    }
                });
            }
            AuthedDevice { device_id }
        });
        Box::pin(std::future::ready(device))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issued_tokens_authenticate_until_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let phone = store.issue("Phone", None).unwrap();
        let tablet = store.issue("Tablet", None).unwrap();
        assert_ne!(phone.token, tablet.token);
        assert_ne!(phone.device.id, tablet.device.id);
        assert_eq!(phone.token.len(), 43);

        let hash = token_sha256(&phone.token);
        assert_eq!(
            store.device_for_token_hash(&hash),
            Some(phone.device.id.clone())
        );
        assert_eq!(
            store
                .list()
                .unwrap()
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>(),
            ["Phone", "Tablet"]
        );

        assert!(store.revoke(&phone.device.id).unwrap());
        assert!(!store.revoke(&phone.device.id).unwrap());
        assert_eq!(store.device_for_token_hash(&hash), None);
        assert_eq!(
            store.device_for_token_hash(&token_sha256(&tablet.token)),
            Some(tablet.device.id.clone())
        );
        assert_eq!(store.list().unwrap(), [tablet.device]);
    }

    #[test]
    fn subscribers_hear_of_every_device_added_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let mut changes = store.subscribe();
        let issued = store.issue("Phone", None).unwrap();
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();
        store.store_last_seen(&issued.device.id, 1).unwrap();
        assert!(!changes.has_changed().unwrap());
        assert!(!store.revoke("no-such-device").unwrap());
        assert!(!changes.has_changed().unwrap());
        assert!(store.revoke(&issued.device.id).unwrap());
        assert!(changes.has_changed().unwrap());
    }

    #[test]
    fn devices_survive_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let issued = DeviceStore::open(dir.path())
            .unwrap()
            .issue("Phone", None)
            .unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        assert_eq!(
            store.device_for_token_hash(&token_sha256(&issued.token)),
            Some(issued.device.id.clone())
        );
        assert_eq!(store.list().unwrap(), [issued.device]);
    }

    #[test]
    fn the_file_never_holds_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let issued = store.issue("Phone", None).unwrap();
        let bytes = std::fs::read(store.path()).unwrap();
        let contains = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(!contains(issued.token.as_bytes()));
        assert!(!contains(&URL_SAFE_NO_PAD.decode(&issued.token).unwrap()));
        assert!(contains(&token_sha256(&issued.token)));
        assert!(!format!("{issued:?}").contains(&issued.token));
    }

    #[test]
    fn last_seen_is_written_at_most_once_a_minute() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let issued = store.issue("Phone", None).unwrap();
        // Pairing counts as being seen.
        let paired = issued.device.created_at_ms;
        assert_eq!(issued.device.last_seen_at_ms, Some(paired));
        assert_eq!(store.list().unwrap()[0].last_seen_at_ms, Some(paired));

        let hash = token_sha256(&issued.token);
        let id = issued.device.id.clone();
        assert_eq!(store.seen(&hash, paired + 59_999), Some((id.clone(), None)));
        let later = paired + 60_000;
        assert_eq!(store.seen(&hash, later), Some((id.clone(), Some(later))));
        assert_eq!(store.seen(&hash, later + 59_999), Some((id.clone(), None)));
        assert_eq!(store.seen(&[0; 32], later + 60_000), None);

        store.store_last_seen(&id, later).unwrap();
        // An older write landing late doesn't move it back.
        store.store_last_seen(&id, paired).unwrap();
        assert_eq!(store.list().unwrap()[0].last_seen_at_ms, Some(later));
        // Reopened, the index starts from what was stored.
        drop(store);
        let store = DeviceStore::open(dir.path()).unwrap();
        assert_eq!(store.seen(&hash, later + 10_000), Some((id, None)));
    }

    fn last_synced(store: &DeviceStore) -> (Option<i64>, Option<u64>) {
        let device = &store.list().unwrap()[0];
        (device.last_synced_at_ms, device.last_synced_rev)
    }

    #[test]
    fn a_sync_is_stored_when_its_rev_is_new_or_a_minute_on() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let issued = store.issue("Phone", None).unwrap();
        let id = issued.device.id.clone();
        let t = issued.device.created_at_ms;
        // Pairing isn't a sync.
        assert_eq!(issued.device.last_synced_at_ms, None);
        assert_eq!(last_synced(&store), (None, None));

        let mut changes = store.subscribe();
        changes.borrow_and_update();
        assert!(store.synced(&id, 5, t + 1_000).unwrap());
        assert!(changes.has_changed().unwrap(), "the app reloads the list");
        changes.borrow_and_update();
        // The same rev again within the minute: nothing to store.
        assert!(!store.synced(&id, 5, t + 60_999).unwrap());
        assert!(!changes.has_changed().unwrap());
        assert_eq!(last_synced(&store), (Some(t + 1_000), Some(5)));
        // A new rev is stored at once.
        assert!(store.synced(&id, 7, t + 2_000).unwrap());
        assert_eq!(last_synced(&store), (Some(t + 2_000), Some(7)));
        // The same rev a minute on refreshes the time.
        assert!(store.synced(&id, 7, t + 62_000).unwrap());
        assert_eq!(last_synced(&store), (Some(t + 62_000), Some(7)));
        assert!(!store.synced("not-a-device", 1, t).unwrap());

        // Reopened, it keeps both; an older ack landing late changes nothing.
        drop(store);
        let store = DeviceStore::open(dir.path()).unwrap();
        assert!(!store.synced(&id, 6, t + 3_000).unwrap());
        assert_eq!(last_synced(&store), (Some(t + 62_000), Some(7)));
    }

    #[test]
    fn catching_up_with_downloads_refreshes_the_last_sync() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let issued = store.issue("Phone", None).unwrap();
        let (id, t) = (issued.device.id, issued.device.created_at_ms);

        // Not before it has the library.
        assert!(!store.synced_downloads(&id, t).unwrap());
        assert_eq!(last_synced(&store), (None, None));

        assert!(store.synced(&id, 5, t).unwrap());
        assert!(!store.synced_downloads(&id, t + 59_999).unwrap());
        assert!(store.synced_downloads(&id, t + 60_000).unwrap());
        assert_eq!(last_synced(&store), (Some(t + 60_000), Some(5)));
        // The time never goes back.
        drop(store);
        let store = DeviceStore::open(dir.path()).unwrap();
        assert!(!store.synced_downloads(&id, t + 1_000).unwrap());
        assert!(store.synced_downloads(&id, t + 60_001).unwrap());
        assert_eq!(last_synced(&store), (Some(t + 60_001), Some(5)));
        assert!(!store.synced_downloads("not-a-device", t).unwrap());
    }

    #[test]
    fn a_device_pairing_again_has_not_synced_yet() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let first = store.issue("Phone", Some(&install_id("phone"))).unwrap();
        let id = first.device.id.clone();
        assert!(store.synced(&id, 3, first.device.created_at_ms).unwrap());

        let again = store.issue("Phone", Some(&install_id("phone"))).unwrap();
        assert!(again.replaced);
        assert_eq!(last_synced(&store), (None, None));
        // Its first sync after pairing again is stored at once, same rev or not.
        assert!(store.synced(&id, 3, again.device.created_at_ms).unwrap());
    }

    #[test]
    fn a_version_1_database_gains_last_synced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DEVICES_FILE);
        let hash = [7u8; 32];
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE devices (
                    id TEXT PRIMARY KEY NOT NULL,
                    name TEXT NOT NULL,
                    token_sha256 BLOB NOT NULL UNIQUE CHECK (length(token_sha256) = 32),
                    created_at_ms INTEGER NOT NULL,
                    last_seen_at_ms INTEGER,
                    install_id TEXT
                );
                CREATE UNIQUE INDEX devices_install_id ON devices (install_id)
                    WHERE install_id IS NOT NULL;
                PRAGMA user_version = 1;",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO devices (id, name, token_sha256, created_at_ms, last_seen_at_ms) \
                 VALUES ('old', 'Phone', ?1, 5, 6)",
                [&hash[..]],
            )
            .unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }

        let store = DeviceStore::open(dir.path()).unwrap();
        let version: i64 = store
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(
            store.list().unwrap(),
            vec![PairedDevice {
                id: "old".into(),
                name: "Phone".into(),
                created_at_ms: 5,
                last_seen_at_ms: Some(6),
                last_synced_at_ms: None,
                last_synced_rev: None,
                supports_downloads: false,
                free_bytes: None,
                total_bytes: None,
                shape: None,
                capabilities: None,
                customization_status: None,
            }]
        );
        assert_eq!(store.device_for_token_hash(&hash).as_deref(), Some("old"));
        assert!(store.synced("old", 1, 10).unwrap());
    }

    #[test]
    fn a_version_2_database_gains_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DEVICES_FILE);
        let hash = [9u8; 32];
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE devices (
                    id TEXT PRIMARY KEY NOT NULL,
                    name TEXT NOT NULL,
                    token_sha256 BLOB NOT NULL UNIQUE CHECK (length(token_sha256) = 32),
                    created_at_ms INTEGER NOT NULL,
                    last_seen_at_ms INTEGER,
                    install_id TEXT,
                    last_synced_at_ms INTEGER,
                    last_synced_rev INTEGER
                );
                CREATE UNIQUE INDEX devices_install_id ON devices (install_id)
                    WHERE install_id IS NOT NULL;
                PRAGMA user_version = 2;",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO devices (id, name, token_sha256, created_at_ms, last_seen_at_ms, \
                 last_synced_at_ms, last_synced_rev) VALUES ('old', 'Phone', ?1, 5, 6, 7, 8)",
                [&hash[..]],
            )
            .unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }

        let store = DeviceStore::open(dir.path()).unwrap();
        let version: i64 = store
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(
            store.list().unwrap(),
            vec![PairedDevice {
                id: "old".into(),
                name: "Phone".into(),
                created_at_ms: 5,
                last_seen_at_ms: Some(6),
                last_synced_at_ms: Some(7),
                last_synced_rev: Some(8),
                supports_downloads: false,
                free_bytes: None,
                total_bytes: None,
                shape: None,
                capabilities: None,
                customization_status: None,
            }]
        );
        assert_eq!(
            store.download_plan("old").unwrap(),
            Some(spiral_sync::DownloadPlan::default())
        );
        assert_eq!(
            store.held_set("old").unwrap(),
            Some(spiral_sync::HeldSet::new())
        );
        assert_eq!(
            store.store_hello("old", true, Some(42), Some(64)).unwrap(),
            Some(true)
        );
        // Reopened, it is at the latest version and keeps what was stored.
        drop(store);
        let store = DeviceStore::open(dir.path()).unwrap();
        let device = &store.list().unwrap()[0];
        assert!(device.supports_downloads);
        assert_eq!(device.free_bytes, Some(42));
        assert_eq!(device.total_bytes, Some(64));
    }

    #[test]
    fn a_version_3_database_gains_the_storage_size() {
        let dir = tempfile::tempdir().unwrap();
        let id = {
            let store = DeviceStore::open(dir.path()).unwrap();
            let id = store.issue("Phone", None).unwrap().device.id;
            store.store_hello(&id, true, Some(42), Some(64)).unwrap();
            store
                .conn()
                .execute_batch(
                    "ALTER TABLE devices DROP COLUMN total_bytes; \
                     ALTER TABLE devices DROP COLUMN shape; \
                     ALTER TABLE devices DROP COLUMN capabilities; \
                     ALTER TABLE devices DROP COLUMN customization_status; \
                     PRAGMA user_version = 3;",
                )
                .unwrap();
            id
        };

        let store = DeviceStore::open(dir.path()).unwrap();
        let device = &store.list().unwrap()[0];
        assert_eq!(device.free_bytes, Some(42));
        assert_eq!(device.total_bytes, None);
        assert_eq!(
            store.store_hello(&id, true, Some(42), Some(64)).unwrap(),
            Some(true)
        );
        assert_eq!(store.list().unwrap()[0].total_bytes, Some(64));
    }

    #[test]
    fn a_version_4_database_gains_the_shape() {
        let dir = tempfile::tempdir().unwrap();
        let id = {
            let store = DeviceStore::open(dir.path()).unwrap();
            let id = store.issue("Phone", None).unwrap().device.id;
            store.store_hello(&id, true, Some(42), Some(64)).unwrap();
            store
                .conn()
                .execute_batch(
                    "ALTER TABLE devices DROP COLUMN shape; \
                     ALTER TABLE devices DROP COLUMN capabilities; \
                     ALTER TABLE devices DROP COLUMN customization_status; \
                     PRAGMA user_version = 4;",
                )
                .unwrap();
            id
        };

        let store = DeviceStore::open(dir.path()).unwrap();
        let device = &store.list().unwrap()[0];
        assert_eq!(device.total_bytes, Some(64));
        assert_eq!(device.shape, None);
        assert!(store.store_shape(&id, Some(&shape())).unwrap());
        assert_eq!(store.list().unwrap()[0].shape, Some(shape()));
    }

    #[test]
    fn a_version_5_database_gains_customization() {
        let dir = tempfile::tempdir().unwrap();
        let id = {
            let store = DeviceStore::open(dir.path()).unwrap();
            let id = store.issue("Phone", None).unwrap().device.id;
            store.store_shape(&id, Some(&shape())).unwrap();
            store
                .conn()
                .execute_batch(
                    "ALTER TABLE devices DROP COLUMN capabilities; \
                     ALTER TABLE devices DROP COLUMN customization_status; \
                     PRAGMA user_version = 5;",
                )
                .unwrap();
            id
        };

        let store = DeviceStore::open(dir.path()).unwrap();
        let device = &store.list().unwrap()[0];
        assert_eq!(device.shape, Some(shape()));
        assert_eq!(device.capabilities, None);
        assert!(store
            .store_capabilities(&id, Some(&capabilities()))
            .unwrap());
        assert_eq!(store.capabilities(&id).unwrap(), Some(capabilities()));
    }

    fn capabilities() -> Capabilities {
        Capabilities {
            kinds: [("theme".into(), [1].into())].into(),
            fonts: ["inter".into()].into(),
        }
    }

    #[test]
    fn capabilities_and_status_are_stored_until_paired_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let install = DeviceInstallId::new("install-1").unwrap();
        let id = store.issue("Phone", Some(&install)).unwrap().device.id;
        let mut changes = store.subscribe();
        changes.mark_unchanged();
        assert_eq!(store.capabilities(&id).unwrap(), None);
        assert_eq!(store.capabilities("nobody").unwrap(), None);
        assert!(!store.store_capabilities(&id, None).unwrap());
        assert!(!changes.has_changed().unwrap());
        assert!(store
            .store_capabilities(&id, Some(&capabilities()))
            .unwrap());
        assert!(changes.has_changed().unwrap());
        assert!(!store
            .store_capabilities(&id, Some(&capabilities()))
            .unwrap());
        assert!(!store
            .store_capabilities("nobody", Some(&capabilities()))
            .unwrap());

        let status = CustomizationStatus {
            revision: spiral_sync::CustomizationRevision(3),
            slots: vec![spiral_sync::SlotStatus {
                slot: "visualizer".into(),
                item: None,
                state: spiral_sync::SlotState::Failed,
                detail: Some("stopped".into()),
            }],
        };
        assert!(store.store_customization_status(&id, &status).unwrap());
        assert!(!store.store_customization_status(&id, &status).unwrap());
        let device = &store.list().unwrap()[0];
        assert_eq!(device.capabilities, Some(capabilities()));
        assert_eq!(device.customization_status, Some(status));

        // Paired again, it may be another device: its next hello says.
        store.issue("Phone", Some(&install)).unwrap();
        let device = &store.list().unwrap()[0];
        assert_eq!(device.capabilities, None);
        assert_eq!(device.customization_status, None);
    }

    fn shape() -> DeviceShape {
        DeviceShape {
            kind: spiral_sync::DeviceKind::Phone,
            screen: [1206, 2622],
            front: spiral_sync::DeviceFront::Pill,
        }
    }

    #[test]
    fn a_shape_is_stored_until_the_device_says_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let install = DeviceInstallId::new("install-1").unwrap();
        let id = store.issue("Phone", Some(&install)).unwrap().device.id;
        let mut changes = store.subscribe();
        changes.mark_unchanged();
        assert!(!store.store_shape(&id, None).unwrap());
        assert!(!changes.has_changed().unwrap());
        assert!(store.store_shape(&id, Some(&shape())).unwrap());
        assert!(changes.has_changed().unwrap());
        assert!(!store.store_shape(&id, Some(&shape())).unwrap());
        assert!(!store.store_shape("nobody", Some(&shape())).unwrap());
        // Paired again, it may be another device: its next hello says.
        store.issue("Phone", Some(&install)).unwrap();
        assert_eq!(store.list().unwrap()[0].shape, None);
    }

    #[test]
    fn a_hello_is_stored_and_a_change_is_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let id = store.issue("Phone", None).unwrap().device.id;
        let mut changes = store.subscribe();
        changes.mark_unchanged();
        assert_eq!(
            store.store_hello(&id, false, None, None).unwrap(),
            Some(false)
        );
        assert!(!changes.has_changed().unwrap());
        assert_eq!(
            store
                .store_hello(&id, true, Some(u64::MAX), Some(1))
                .unwrap(),
            Some(true)
        );
        assert!(changes.has_changed().unwrap());
        // Past what SQLite holds, it is stored as the most it can.
        assert_eq!(store.list().unwrap()[0].free_bytes, Some(i64::MAX as u64));
        assert_eq!(store.store_hello("nobody", true, None, None).unwrap(), None);
    }

    #[tokio::test]
    async fn authenticating_touches_presence_and_a_revoke_drops_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DeviceStore::open(dir.path()).unwrap());
        let auth = DeviceAuth::new(Arc::clone(&store));
        let phone = store.issue("Phone", None).unwrap();
        let tablet = store.issue("Tablet", None).unwrap();
        // Pairing alone doesn't connect a device; its first request does.
        assert!(store.presence().connected().is_empty());
        auth.authenticate(&phone.token).await.unwrap();
        auth.authenticate(&tablet.token).await.unwrap();
        assert_eq!(store.presence().connected().len(), 2);
        assert_eq!(auth.authenticate("not-a-token").await, None);
        assert_eq!(store.presence().connected().len(), 2);

        let hold = store.presence().hold(&phone.device.id);
        assert!(store.revoke(&phone.device.id).unwrap());
        assert_eq!(
            store.presence().connected(),
            std::collections::BTreeSet::from([tablet.device.id.clone()])
        );
        drop(hold);
        // A revoked token touches nothing.
        assert_eq!(auth.authenticate(&phone.token).await, None);
        assert!(!store.presence().connected().contains(&phone.device.id));
    }

    #[tokio::test]
    async fn device_auth_follows_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DeviceStore::open(dir.path()).unwrap());
        let auth = DeviceAuth::new(Arc::clone(&store));
        let issued = store.issue("Phone", None).unwrap();
        assert_eq!(
            auth.authenticate(&issued.token).await,
            Some(AuthedDevice {
                device_id: issued.device.id.clone()
            })
        );
        assert_eq!(auth.authenticate("not-a-token").await, None);
        assert_eq!(auth.authenticate("").await, None);
        store.revoke(&issued.device.id).unwrap();
        assert_eq!(auth.authenticate(&issued.token).await, None);
    }

    #[cfg(unix)]
    #[test]
    fn the_database_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("host");
        let store = DeviceStore::open(&dir).unwrap();
        store.issue("Phone", None).unwrap();
        assert_eq!(mode(&dir.join(DEVICES_FILE)), 0o600);
        assert_eq!(mode(&dir), 0o700);
        // SQLite's journal, while it exists, takes the database's mode.
        assert!(std::fs::read_dir(&dir).unwrap().all(|entry| {
            let path = entry.unwrap().path();
            mode(&path) == 0o600
        }));
    }

    /// The same refusals as the identity key, through the shared checks.
    #[cfg(unix)]
    #[test]
    fn a_database_others_could_control_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let set_mode = |p: &Path, mode| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        let root = tempfile::tempdir().unwrap();

        let readable = root.path().join("readable");
        DeviceStore::open(&readable).unwrap();
        set_mode(&readable.join(DEVICES_FILE), 0o644);
        let err = DeviceStore::open(&readable).unwrap_err();
        assert!(err.to_string().contains("chmod 600"), "{err}");

        let shared = root.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        set_mode(&shared, 0o777);
        let err = DeviceStore::open(&shared).unwrap_err();
        assert!(err.to_string().contains("chmod 700"), "{err}");
        assert!(!shared.join(DEVICES_FILE).exists());

        let linked = root.path().join("linked");
        std::fs::create_dir(&linked).unwrap();
        set_mode(&linked, 0o700);
        let elsewhere = root.path().join("elsewhere.db");
        std::os::unix::fs::symlink(&elsewhere, linked.join(DEVICES_FILE)).unwrap();
        let err = DeviceStore::open(&linked).unwrap_err();
        assert!(err.to_string().contains("symbolic link"), "{err}");
        assert!(!elsewhere.exists(), "the link's target is never created");
    }

    /// Two stores on one file would each keep their own token index, so a
    /// revoke through one would miss the other. The second open fails.
    #[test]
    fn only_one_store_opens_a_file_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let err = DeviceStore::open(dir.path()).unwrap_err();
        assert!(matches!(err, DeviceStoreError::InUse { .. }), "{err}");
        assert!(err.to_string().contains("shares it"), "{err}");
        // The refused open changed nothing; the first store still works.
        let issued = store.issue("Phone", None).unwrap();
        assert!(store.revoke(&issued.device.id).unwrap());
        // Once it is closed, the file opens again.
        drop(store);
        DeviceStore::open(dir.path()).unwrap();
    }

    #[test]
    fn a_newer_schema_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        store
            .conn()
            .execute_batch("PRAGMA user_version = 99")
            .unwrap();
        drop(store);
        let err = DeviceStore::open(dir.path()).unwrap_err();
        assert!(
            matches!(err, DeviceStoreError::NewerSchema { version: 99, .. }),
            "{err}"
        );
    }

    #[test]
    fn a_second_device_with_a_taken_name_is_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        assert_eq!(store.issue("iPhone", None).unwrap().device.name, "iPhone");
        assert_eq!(
            store.issue("iPhone", None).unwrap().device.name,
            "iPhone (2)"
        );
        let third = store.issue("iphone", None).unwrap();
        assert_eq!(third.device.name, "iphone (3)");
        let names: Vec<_> = store.list().unwrap().into_iter().map(|d| d.name).collect();
        assert_eq!(names, ["iPhone", "iPhone (2)", "iphone (3)"]);
        // Once a name is free again, it is used as is.
        let first = store.list().unwrap().remove(0);
        store.revoke(&first.id).unwrap();
        assert_eq!(store.issue("iPhone", None).unwrap().device.name, "iPhone");
    }

    fn install_id(text: &str) -> DeviceInstallId {
        DeviceInstallId::new(text).unwrap()
    }

    #[test]
    fn a_device_pairing_again_replaces_its_old_pairing() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let phone = install_id("phone-1");
        let first = store.issue("iPhone", Some(&phone)).unwrap();
        assert!(!first.replaced);
        store.issue("iPad", Some(&install_id("tablet-1"))).unwrap();

        // The phone forgot the host and pairs again: same row, not "iPhone (2)".
        let again = store.issue("iPhone", Some(&phone)).unwrap();
        assert!(again.replaced);
        assert_eq!(again.device.id, first.device.id);
        assert_eq!(again.device.name, "iPhone");
        // Sorted: both may be paired in the same millisecond.
        let mut names: Vec<_> = store.list().unwrap().into_iter().map(|d| d.name).collect();
        names.sort();
        assert_eq!(names, ["iPad", "iPhone"]);

        // Only the new token works.
        let old = token_sha256(&first.token);
        let new = token_sha256(&again.token);
        assert_eq!(store.device_for_token_hash(&old), None);
        assert_eq!(
            store.device_for_token_hash(&new),
            Some(first.device.id.clone())
        );
        // And it stays that way across a reopen.
        drop(store);
        let store = DeviceStore::open(dir.path()).unwrap();
        assert_eq!(store.device_for_token_hash(&old), None);
        assert_eq!(store.device_for_token_hash(&new), Some(first.device.id));
    }

    #[test]
    fn a_re_paired_device_takes_its_new_name_numbered_against_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let phone = install_id("phone-1");
        store.issue("iPhone", Some(&phone)).unwrap();
        store
            .issue("Work phone", Some(&install_id("phone-2")))
            .unwrap();
        // Renamed on the device, to a name another device has.
        let again = store.issue("Work phone", Some(&phone)).unwrap();
        assert!(again.replaced);
        assert_eq!(again.device.name, "Work phone (2)");
        assert_eq!(store.list().unwrap().len(), 2);
    }

    #[test]
    fn devices_without_an_install_id_are_always_new() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        store.issue("iPhone", None).unwrap();
        let second = store.issue("iPhone", None).unwrap();
        assert!(!second.replaced);
        assert_eq!(second.device.name, "iPhone (2)");
        // And another device's install id doesn't match them.
        let third = store.issue("iPhone", Some(&install_id("phone-1"))).unwrap();
        assert!(!third.replaced);
        assert_eq!(store.list().unwrap().len(), 3);
    }

    #[test]
    fn a_device_takes_the_name_it_says_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let phone = store.issue("iPhone", None).unwrap().device;
        let mut changes = store.subscribe();
        changes.borrow_and_update();

        // The same name changes nothing, and isn't a change.
        assert_eq!(
            store.rename(&phone.id, "iPhone").unwrap().as_deref(),
            Some("iPhone")
        );
        assert!(!changes.has_changed().unwrap());

        // A new one is stored, and is.
        assert_eq!(
            store
                .rename(&phone.id, "Bryan's iPhone")
                .unwrap()
                .as_deref(),
            Some("Bryan's iPhone")
        );
        assert!(changes.has_changed().unwrap());
        assert_eq!(store.list().unwrap()[0].name, "Bryan's iPhone");
        assert_eq!(store.rename("no-such-device", "x").unwrap(), None);
    }

    #[test]
    fn a_renamed_device_is_numbered_against_the_others_and_keeps_its_number() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        store.issue("iPhone", None).unwrap();
        let tablet = store.issue("iPad", None).unwrap().device;
        // Renamed to a name another device has: numbered.
        assert_eq!(
            store.rename(&tablet.id, "iPhone").unwrap().as_deref(),
            Some("iPhone (2)")
        );
        // Saying it again keeps the number.
        assert_eq!(
            store.rename(&tablet.id, "iPhone").unwrap().as_deref(),
            Some("iPhone (2)")
        );

        // A third, then the second goes: the third keeps "(3)" rather than
        // moving to the "(2)" now free.
        let third = store.issue("iPhone", None).unwrap().device;
        assert_eq!(third.name, "iPhone (3)");
        store.revoke(&tablet.id).unwrap();
        assert_eq!(
            store.rename(&third.id, "iPhone").unwrap().as_deref(),
            Some("iPhone (3)")
        );
    }

    #[test]
    fn numbered_names_are_recognized() {
        assert!(is_name_or_numbered("iPhone", "iPhone"));
        assert!(is_name_or_numbered("iPhone (12)", "iPhone"));
        assert!(!is_name_or_numbered("iPhone ()", "iPhone"));
        assert!(!is_name_or_numbered("iPhone (x)", "iPhone"));
        assert!(!is_name_or_numbered("iPad (2)", "iPhone"));
    }

    #[test]
    fn rename_if_asks_only_for_a_real_change() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let phone = store.issue("Phone", None).unwrap().device;
        let mut changes = store.subscribe();
        changes.mark_unchanged();
        let mut asked = false;
        assert_eq!(
            store
                .rename_if(&phone.id, "Phone", || {
                    asked = true;
                    false
                })
                .unwrap(),
            Some(Renamed::Unchanged("Phone".into()))
        );
        assert!(!asked, "the same name is free");
        assert_eq!(
            store.rename_if(&phone.id, "iPhone", || false).unwrap(),
            Some(Renamed::Held)
        );
        assert_eq!(store.list().unwrap()[0].name, "Phone");
        assert!(!changes.has_changed().unwrap());
        assert_eq!(
            store.rename_if(&phone.id, "iPhone", || true).unwrap(),
            Some(Renamed::Changed("iPhone".into()))
        );
        assert!(changes.has_changed().unwrap());
        assert_eq!(store.rename_if("nobody", "x", || true).unwrap(), None);
    }
}
