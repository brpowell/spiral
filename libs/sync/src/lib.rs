//! Spiral library sync, shared by every host and client.
//!
//! A library host owns the catalog. It counts every catalog change with a
//! per-library [`Rev`] and keeps a change log holding each entity's latest
//! change. A client syncs by taking a [`Snapshot`] once, then asking for the
//! changes since the rev it last applied. [`plan_sync`] decides which of the
//! two a client needs; the host runs it on every changes request too.
//!
//! Pairing (`PairingInvite`, `PairRequest`, `PairWaitRequest`, `PairResponse`) is how a client
//! gets the host's key pin and its own bearer token in the first place. A
//! fresh invite also tells a paired client where its host is now, without
//! pairing again.
//! [`DownloadPlan`], [`wanted_set`] and [`HeldSet`] are offline downloads:
//! which tracks a device should store, and which it does; [`download_status`]
//! says where one track stands on one device.
//! [`customization`] is what a host shows on its devices: themes and
//! visualizers resolved per slot, and the files they need by hash.
//! `DeviceMessage` is what a device says on the live channel it holds open to
//! its host.
//! [`discovery`] is how a paired client finds its host again on the LAN: a
//! hint only, never trusted as identity.
//!
//! This crate holds plain data and logic only: no transport, UI or runtime.
//! Requests and responses are serde types, so any transport can carry them.
//! The `host` feature adds `host_db`, which reads them from a host's SQLite
//! library; clients leave it off. The `client` feature adds `replica`, the
//! client's own SQLite copy of the catalog, which applies them; hosts leave it
//! off.

pub mod customization;
pub mod discovery;
mod download_status;
mod downloads;
#[cfg(feature = "host")]
pub mod host_db;
#[cfg(feature = "host")]
pub mod host_listens;
mod ids;
mod listens;
#[cfg(feature = "host")]
mod live;
mod pairing;
mod plan;
mod protocol;
mod records;
#[cfg(feature = "client")]
pub mod replica;

pub use customization::{
    Capabilities, CustomizationResponse, CustomizationRevision, CustomizationStatus, FileHash,
    FileHasher, ItemId, KindLimits, LimitError, Slot, SlotFile, SlotItem, SlotKind, SlotState,
    SlotStatus, ThemePayload, APPEARANCE_SLOT, VISUALIZER_SLOT,
};
pub use download_status::{download_status, DownloadStatus, GroupCoverage, GroupDownloadStatus};
pub use downloads::{
    wanted_set, DownloadPlan, EditTimeMs, HeldDelta, HeldInventory, HeldReport, HeldReportResponse,
    HeldSet, HeldTrack, OverrideState, PlanEdit, PlanPatch, SwitchOffChoice, TrackOverride,
    HELD_SET_HASH_CONTEXT,
};
pub use ids::{LibraryId, Rev};
pub use listens::{
    ListenDevice, ListenRecord, ListenUpload, ListenUploadResponse, ListensPage, ListensQuery,
    NewListen, MAX_UPLOAD_LISTENS,
};
#[cfg(feature = "host")]
pub use live::{DeviceMessage, HostMessage, LIVE_VERSION};
pub use pairing::{
    clean_device_name, local_host_name, pairing_check_code, same_device_name, unique_device_name,
    DeviceFront, DeviceHello, DeviceInstallId, DeviceKind, DeviceShape, HostAddresses, InviteError,
    PairClaimResponse, PairRefused, PairRefusedReason, PairRequest, PairResponse, PairWaitRequest,
    PairingAttempt, PairingInvite, PairingNonce, PairingSecret, ReconnectRequest,
    INVITE_URI_PREFIX, MAX_DEVICE_NAME_BYTES, MAX_DEVICE_NAME_GRAPHEMES, MAX_INSTALL_ID_BYTES,
    MAX_INVITE_HOSTS, MAX_MARKS_PER_CHARACTER, PAIRING_CHECK_CONTEXT, PAIRING_VERSION,
};
pub use plan::{plan_sync, ResnapshotReason, SyncAction};
pub use protocol::{Change, ChangeSet, ChangesResponse, HostState, Snapshot, SyncCursor};
pub use records::{
    ArtLink, ArtworkInfo, Entity, GenreSetting, KeyError, Playlist, PlaylistTrack, Record,
    RecordKey, Track, TrackLyrics,
};
