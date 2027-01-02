//! The replica object: open, plan, apply, listen.

use crate::SpiralError;
use spiral_sync::replica::{self as sync_replica, ReplicaError};
use spiral_sync::{Entity, LibraryId, ResnapshotReason, Rev};
use std::sync::{Arc, Mutex, MutexGuard};

/// The library and rev a replica holds.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCursor {
    pub library_id: String,
    pub rev: u64,
}

impl From<spiral_sync::SyncCursor> for SyncCursor {
    fn from(c: spiral_sync::SyncCursor) -> Self {
        SyncCursor {
            library_id: c.library_id.as_str().to_owned(),
            rev: c.rev.0,
        }
    }
}

/// Where a host's change feed stands (`GET /v1/sync/state`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostState {
    pub library_id: String,
    pub rev: u64,
    pub oldest_rev: u64,
}

impl From<HostState> for spiral_sync::HostState {
    fn from(h: HostState) -> Self {
        spiral_sync::HostState {
            library_id: LibraryId::new(h.library_id),
            rev: Rev(h.rev),
            oldest_rev: Rev(h.oldest_rev),
        }
    }
}

/// Why the client must take a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SnapshotReason {
    /// The replica has never synced.
    NeverSynced,
    /// The replica holds another library.
    DifferentLibrary,
    /// The replica has seen revs the host doesn't have (a restored host).
    ClientAhead,
    /// The host no longer has every change after the replica's rev.
    Compacted,
    /// The changes handed to the replica don't continue its cursor.
    CursorMismatch,
}

impl From<ResnapshotReason> for SnapshotReason {
    fn from(r: ResnapshotReason) -> Self {
        match r {
            ResnapshotReason::NeverSynced => SnapshotReason::NeverSynced,
            ResnapshotReason::DifferentLibrary => SnapshotReason::DifferentLibrary,
            ResnapshotReason::ClientAhead => SnapshotReason::ClientAhead,
            ResnapshotReason::Compacted => SnapshotReason::Compacted,
        }
    }
}

/// What to fetch to catch up with a host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SyncAction {
    UpToDate,
    /// `GET /v1/sync/changes?since=`.
    FetchChanges {
        since: u64,
    },
    /// `GET /v1/sync/snapshot`.
    Snapshot {
        reason: SnapshotReason,
    },
}

impl From<spiral_sync::SyncAction> for SyncAction {
    fn from(a: spiral_sync::SyncAction) -> Self {
        match a {
            spiral_sync::SyncAction::UpToDate => SyncAction::UpToDate,
            spiral_sync::SyncAction::FetchChanges { since } => {
                SyncAction::FetchChanges { since: since.0 }
            }
            spiral_sync::SyncAction::Resnapshot { reason } => SyncAction::Snapshot {
                reason: reason.into(),
            },
        }
    }
}

/// A kind of synced record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum SyncEntity {
    Track,
    Playlist,
    PlaylistTrack,
    TrackLyrics,
    TrackArtwork,
    ArtistArtwork,
    PlaylistArtwork,
    GenreSetting,
}

impl From<Entity> for SyncEntity {
    fn from(e: Entity) -> Self {
        match e {
            Entity::Track => SyncEntity::Track,
            Entity::Playlist => SyncEntity::Playlist,
            Entity::PlaylistTrack => SyncEntity::PlaylistTrack,
            Entity::TrackLyrics => SyncEntity::TrackLyrics,
            Entity::TrackArtwork => SyncEntity::TrackArtwork,
            Entity::ArtistArtwork => SyncEntity::ArtistArtwork,
            Entity::PlaylistArtwork => SyncEntity::PlaylistArtwork,
            Entity::GenreSetting => SyncEntity::GenreSetting,
        }
    }
}

/// What one committed apply changed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReplicaUpdate {
    /// The cursor the replica now holds.
    pub cursor: SyncCursor,
    /// The kinds of record written or deleted. Empty when a change set held
    /// nothing new.
    pub entities: Vec<SyncEntity>,
    /// A snapshot replaced everything: refresh all of it.
    pub replaced: bool,
}

impl From<sync_replica::ReplicaUpdate> for ReplicaUpdate {
    fn from(u: sync_replica::ReplicaUpdate) -> Self {
        ReplicaUpdate {
            cursor: u.cursor.into(),
            entities: u.entities.into_iter().map(Into::into).collect(),
            replaced: u.replaced,
        }
    }
}

/// What applying a changes response did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChangesOutcome {
    /// The changes are applied.
    Applied { update: ReplicaUpdate },
    /// Nothing was written: fetch and apply a snapshot. Either the host said
    /// so, or the changes don't continue the replica's cursor.
    NeedsSnapshot { reason: SnapshotReason },
}

/// Hears about each committed apply that wrote something.
///
/// Called on the thread that applied, after the transaction commits and
/// after the replica is unlocked, so it may read the replica. Calls come in
/// apply order: the next apply waits for this call to return, reads don't.
/// Don't apply from inside it: that waits for this call to return and never
/// does. Hop to another queue or task to apply.
#[uniffi::export(callback_interface)]
pub trait ReplicaObserver: Send + Sync {
    fn replica_changed(&self, update: ReplicaUpdate);
}

/// A client's replica of one host's catalog, in its own SQLite file.
///
/// Safe to share between threads and Swift tasks: calls take turns on one
/// connection. Other connections may read the file (see the
/// `spiral_sync::replica` docs); this object is its only writer.
#[derive(uniffi::Object)]
pub struct Replica {
    inner: Mutex<sync_replica::Replica>,
    observer: Mutex<Option<Arc<dyn ReplicaObserver>>>,
    /// Held for a whole apply, observer call included, so applies and their
    /// observer calls take turns in order. Taken before `inner` and never
    /// while holding it: a read (which takes only `inner`) never waits behind
    /// an apply that waits on an observer.
    applying: Mutex<()>,
}

/// A poisoned lock only means an earlier call panicked. The replica's state
/// is in SQLite, and an unfinished transaction rolled back when it dropped.
fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Replica {
    fn opened(replica: sync_replica::Replica) -> Arc<Replica> {
        Arc::new(Replica {
            inner: Mutex::new(replica),
            observer: Mutex::new(None),
            applying: Mutex::new(()),
        })
    }

    /// Runs `f` with the replica locked.
    pub(crate) fn with<T>(
        &self,
        f: impl FnOnce(&sync_replica::Replica) -> Result<T, ReplicaError>,
    ) -> Result<T, SpiralError> {
        Ok(f(&lock(&self.inner))?)
    }

    /// Runs `f` with the replica locked for writing. Download bookkeeping
    /// and listens only: catalog applies go through `apply`, which tells the observer.
    pub(crate) fn with_mut<T>(
        &self,
        f: impl FnOnce(&mut sync_replica::Replica) -> Result<T, ReplicaError>,
    ) -> Result<T, SpiralError> {
        Ok(f(&mut lock(&self.inner))?)
    }

    /// Runs an apply, then tells the observer about the update `update_of`
    /// finds in its result, unless that update wrote nothing.
    fn apply<T>(
        &self,
        f: impl FnOnce(&mut sync_replica::Replica) -> Result<T, ReplicaError>,
        update_of: impl FnOnce(&T) -> Option<&ReplicaUpdate>,
    ) -> Result<T, SpiralError> {
        let applying = lock(&self.applying);
        let result = f(&mut lock(&self.inner))?;
        if let Some(update) = update_of(&result) {
            let wrote = update.replaced || !update.entities.is_empty();
            let observer = lock(&self.observer).clone();
            if let (true, Some(observer)) = (wrote, observer) {
                observer.replica_changed(update.clone());
            }
        }
        drop(applying);
        Ok(result)
    }
}

#[uniffi::export]
impl Replica {
    /// Opens the replica at `path`, creating and migrating it as needed.
    /// Plays recorded on it are lost when it closes: an app that plays uses
    /// `open_with_unsent`.
    #[uniffi::constructor]
    pub fn open(path: String) -> Result<Arc<Replica>, SpiralError> {
        Ok(Self::opened(sync_replica::Replica::open(path)?))
    }

    /// `open`, keeping plays the host doesn't have yet in the file at
    /// `unsent_path`. Use one such file for every replica, and keep it when a
    /// replica is deleted: after pairing again, its plays still go to the
    /// library they are from.
    #[uniffi::constructor]
    pub fn open_with_unsent(
        path: String,
        unsent_path: String,
    ) -> Result<Arc<Replica>, SpiralError> {
        let replica = sync_replica::Replica::open_with_unsent(path, unsent_path)?;
        Ok(Self::opened(replica))
    }

    /// Sets (or with `None` removes) the observer.
    pub fn set_observer(&self, observer: Option<Box<dyn ReplicaObserver>>) {
        *lock(&self.observer) = observer.map(Arc::from);
    }

    /// The library and rev the replica holds; `None` before its first
    /// snapshot.
    pub fn cursor(&self) -> Result<Option<SyncCursor>, SpiralError> {
        Ok(self.with(|r| r.cursor())?.map(Into::into))
    }

    /// What to fetch to catch up with `host`.
    pub fn plan(&self, host: HostState) -> Result<SyncAction, SpiralError> {
        let host = host.into();
        Ok(self.with(|r| r.plan(&host))?.into())
    }

    /// Replaces everything with the JSON body of `GET /v1/sync/snapshot`, in
    /// one transaction.
    pub fn apply_snapshot_json(&self, json: Vec<u8>) -> Result<ReplicaUpdate, SpiralError> {
        self.apply(
            |r| r.apply_snapshot_json(&json).map(ReplicaUpdate::from),
            |u| Some(u),
        )
    }

    /// Applies the JSON body of `GET /v1/sync/changes`, in one transaction:
    /// its changes, or [`ChangesOutcome::NeedsSnapshot`] when the host says to
    /// resnapshot or the changes don't continue the cursor.
    pub fn apply_changes_json(&self, json: Vec<u8>) -> Result<ChangesOutcome, SpiralError> {
        self.apply(
            |r| match r.apply_changes_json(&json) {
                Ok(sync_replica::ChangesOutcome::Applied(u)) => {
                    Ok(ChangesOutcome::Applied { update: u.into() })
                }
                Ok(sync_replica::ChangesOutcome::Resnapshot(reason)) => {
                    Ok(ChangesOutcome::NeedsSnapshot {
                        reason: reason.into(),
                    })
                }
                Err(e) if e.needs_snapshot() => Ok(ChangesOutcome::NeedsSnapshot {
                    reason: SnapshotReason::CursorMismatch,
                }),
                Err(e) => Err(e),
            },
            |outcome| match outcome {
                ChangesOutcome::Applied { update } => Some(update),
                ChangesOutcome::NeedsSnapshot { .. } => None,
            },
        )
    }
}
