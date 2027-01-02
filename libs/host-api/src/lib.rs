//! Spiral's host HTTP API: what a library host serves to its clients.
//!
//! [`router`] builds the API over a [`HostLibrary`] (where the data comes
//! from) and an [`Authenticator`] (who may ask). Every route, unknown paths
//! included, requires a bearer token, so an unauthenticated request gets 401
//! before it can learn which paths exist. The exceptions are `POST /v1/pair`
//! and `POST /v1/pair/wait`, present only when the host sets up [`Pairing`]:
//! they check a one-time secret of their own and answer 401 while the
//! [`PairingWindow`] is closed.
//!
//! Paired devices live in a [`DeviceStore`]; [`DeviceAuth`] accepts their
//! tokens. The store's [`DevicePresence`] says which are connected right
//! now: those holding a live channel open, and those with a request in flight
//! or one within [`IDLE_WINDOW`].
//!
//! The crate never binds an address. A host hands [`serve_tls`] any
//! [`axum::serve::Listener`] it opened, with the TLS config of its
//! [`HostIdentity`], or hands [`serve_connection`] a single stream it already
//! connected. Over the network the API is only served over TLS: clients pin
//! the identity's key (see [`HostIdentity::spki_sha256`]).
//!
//! With the `bonjour` feature, an `Advertiser` announces a running host on
//! the LAN as `_spiral._tcp`. That is only a hint for finding the host's
//! address: identity always comes from the pinned key in the TLS handshake,
//! never from an advertisement. See [`advertise`].
//!
//! Routes, all under `/v1`. Sync routes (`/v1/sync/*`) answer JSON and are how
//! a client mirrors the catalog. Content routes serve files to any client.
//!
//! - `POST /v1/pair`: a [`PairRequest`](spiral_sync::PairRequest) in, a
//!   [`PairClaimResponse`](spiral_sync::PairClaimResponse) out. No bearer
//!   token.
//! - `POST /v1/pair/wait`: a [`PairWaitRequest`](spiral_sync::PairWaitRequest)
//!   in, a [`PairResponse`](spiral_sync::PairResponse) out once the user
//!   approves. No bearer token.
//! - `GET /v1/sync/state`: the [`HostState`](spiral_sync::HostState).
//! - `GET /v1/sync/snapshot`: the [`Snapshot`](spiral_sync::Snapshot).
//! - `GET /v1/sync/changes?library_id=&since=`: the
//!   [`ChangesResponse`](spiral_sync::ChangesResponse) for that cursor.
//! - `GET /v1/tracks/{id}/audio`: the track's audio file, with range requests.
//!   MPEG-4 audio (`.m4a`, AAC or ALAC) is sent as `audio/mp4`.
//! - `GET /v1/artwork/{hash}?max=N`: an image, the original or resized to
//!   120, 300, 600 or 1200 px on the longer side.
//! - `PUT /v1/devices/self`: the calling device's
//!   [`DeviceHello`](spiral_sync::DeviceHello): its name, whether it
//!   supports downloads and its free space. With [`Pairing`] set up.
//! - `DELETE /v1/devices/self`: the calling device unpairs itself, with
//!   [`Pairing`] set up. Its own token is the only one it can remove.
//! - `PUT /v1/devices/self/sync`: a [`SyncCursor`](spiral_sync::SyncCursor)
//!   the calling device holds the library up to.
//! - `GET /v1/devices/self/live`: the calling device's live channel, a
//!   WebSocket (HTTP/1.1 upgrade) it holds open for as long as it can. It is
//!   connected meanwhile. Messages: [`DeviceMessage`](spiral_sync::DeviceMessage).
//! - `GET /v1/devices/self/downloads/plan`: the calling device's
//!   [`DownloadPlan`](spiral_sync::DownloadPlan), with an `ETag`;
//!   `If-None-Match` with it answers 304.
//! - `PATCH /v1/devices/self/downloads/plan`: a
//!   [`PlanPatch`](spiral_sync::PlanPatch) in, the whole plan out. Edit
//!   times ahead of the host's clock are clamped to it.
//! - `PUT /v1/devices/self/downloads`: a
//!   [`HeldReport`](spiral_sync::HeldReport) in, a
//!   [`HeldReportResponse`](spiral_sync::HeldReportResponse) out: a delta
//!   whose hash doesn't match the host's copy after it is
//!   `inventory_needed`, and changes nothing.
//!
//! - `GET /v1/listens?epoch=&after=&last=`: the next
//!   [`ListensPage`](spiral_sync::ListensPage) of the listening history.
//! - `POST /v1/listens`: a [`ListenUpload`](spiral_sync::ListenUpload) in,
//!   a [`ListenUploadResponse`](spiral_sync::ListenUploadResponse) out. Both
//!   answer 501 for a library that doesn't share its history.
//!
//! - `GET /v1/customization`: the
//!   [`CustomizationResponse`](spiral_sync::CustomizationResponse) for the
//!   calling device: the slots its hello's
//!   [`Capabilities`](spiral_sync::Capabilities) can render, from the
//!   host's [`CustomizationSource`]. With an `ETag`; `If-None-Match` with it
//!   answers 304.
//! - `GET /v1/files/{sha256}`: a file a current slot names, checked against
//!   its hash and its kind's limits. Immutable.
//! - `PUT /v1/devices/self/customization/status`: a
//!   [`CustomizationStatus`](spiral_sync::CustomizationStatus) the host keeps
//!   for its device page. Optional.
//!
//! The live channel tells a device subscribed to `customization_changed` of
//! each new revision. The customization routes answer 404 on a host without
//! a [`CustomizationSource`].
//!
//! The device routes answer 404 on a host without [`Pairing`]. The download
//! routes take bodies up to [`HostLimits::max_downloads_body_bytes`], read
//! only once the request has authenticated; `POST /v1/listens` takes
//! [`HostLimits::max_listens_body_bytes`] likewise; every other route takes
//! [`HostLimits::max_body_bytes`].
//!
//! [`HostLimits`] bounds how long a request may take to answer, how many run
//! at once and how large a request body may be.

mod admission;
pub mod advertise;
mod artwork;
mod auth;
mod customization;
mod devices;
mod downloads;
mod file_body;
mod identity;
mod library;
mod limits;
mod live;
mod pairing;
mod presence;
mod private_files;
mod routes;
mod serve;
mod sqlite;
mod sync_progress;
mod transfers;

pub use admission::ConnectionTrust;
#[cfg(feature = "bonjour")]
pub use advertise::{AdvertiseConfig, AdvertiseError, Advertiser};
pub use auth::{AuthFuture, AuthedDevice, Authenticator, DevTokenAuth};
pub use customization::{CustomizationFile, CustomizationSource};
pub use devices::{
    token_sha256, DeviceAuth, DeviceStore, DeviceStoreError, IssuedDevice, PairedDevice, Renamed,
    DEVICES_FILE,
};
pub use downloads::plan_etag;
pub use identity::{HostIdentity, IdentityError, IDENTITY_FILE};
pub use library::{is_artwork_hash, ArtworkOriginal, HostFuture, HostLibrary, HostLibraryError};
pub use limits::HostLimits;
pub use pairing::{
    ApproveEveryDevice, CloseReason, ConfirmFuture, OpenedWindow, Pairing, PairingConfig,
    PairingConfirm, PairingWindow, WindowState, WindowStatus,
};
pub use presence::{DevicePresence, PresenceHold, IDLE_WINDOW};
pub use routes::{router, HostApi};
pub use serve::{serve_connection, serve_tls, InvalidServeConfig, PeerIp, ServeConfig};
pub use sqlite::{ListenLog, SqliteHostLibrary, AUDIO_EXTENSIONS};
pub use sync_progress::{SyncProgress, SyncReport};
pub use transfers::{DeviceTransfers, Transfers};
