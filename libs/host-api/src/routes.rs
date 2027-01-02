//! The router and its handlers.

use crate::admission::ConnectionTrust;
use crate::artwork::{self, ResizedBody};
use crate::auth::{require_auth, unauthorized, AuthedDevice, Authenticator};
use crate::customization::{self as custom, CustomizationSource, FileError};
use crate::devices::{now_ms, DeviceStore, Renamed};
use crate::downloads::plan_etag;
use crate::file_body;
use crate::library::{is_artwork_hash, ArtworkOriginal, HostLibrary, HostLibraryError};
use crate::limits::{self, BodyLimits, HostLimits};
use crate::live;
use crate::pairing::{Approved, ClaimError, Pairing, PairingWindow, StoreError, WaitError};
use crate::presence;
use crate::serve::HostStopping;
use axum::body::Body;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::ws::{rejection::WebSocketUpgradeRejection, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Extension, Path as UrlPath, Query, Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONNECTION, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_NONE_MATCH, RANGE, RETRY_AFTER,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Version};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put, MethodRouter};
use axum::{middleware, Json, Router};
use serde::{Deserialize, Serialize};
use spiral_sync::{
    clean_device_name, CustomizationStatus, DeviceHello, FileHash, HeldReport, HeldReportResponse,
    LibraryId, ListenUpload, ListensQuery, PairRefused, PairRefusedReason, PairRequest,
    PairResponse, PairWaitRequest, PlanPatch, ReconnectRequest, Rev, SyncCursor,
    MAX_UPLOAD_LISTENS,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, Semaphore};
use tokio::time::Instant;
use tower::ServiceExt;
use tower_http::services::ServeFile;

/// What the router serves from: the library, who may read it, and where it
/// may cache resized artwork.
#[derive(Clone)]
pub struct HostApi {
    pub library: Arc<dyn HostLibrary>,
    pub auth: Arc<dyn Authenticator>,
    /// Resized artwork is written here, one file per image and size, and
    /// reused. The host owns the folder: keep it out of the Spiral folder,
    /// in an app cache folder or the OS temp dir. It is created on first use.
    pub cache_dir: PathBuf,
    /// Timeout, concurrency and body size limits. [`HostApi::new`] uses
    /// [`HostLimits::default`].
    pub limits: HostLimits,
    /// Device pairing. Without it there is no `POST /v1/pair` or
    /// `POST /v1/pair/wait`, and those paths answer 401 like any unknown one. With it,
    /// `PUT /v1/devices/self` takes the caller's name and
    /// `DELETE /v1/devices/self` removes the caller from its store.
    pub pairing: Option<Pairing>,
    /// What the host shows its devices. Without it, or without
    /// [`pairing`](Self::pairing), the customization routes answer 404.
    pub customization: Option<Arc<dyn CustomizationSource>>,
}

impl HostApi {
    /// `cache_dir` must be outside the Spiral folder, never under `Artwork/`,
    /// whose files the desktop app registers (see [`HostApi::cache_dir`]).
    /// Nothing evicts its files; the host may delete them at any time.
    pub fn new(
        library: impl HostLibrary,
        auth: impl Authenticator,
        cache_dir: impl Into<PathBuf>,
    ) -> Self {
        HostApi {
            library: Arc::new(library),
            auth: Arc::new(auth),
            cache_dir: cache_dir.into(),
            limits: HostLimits::default(),
            pairing: None,
            customization: None,
        }
    }

    /// The same API with `GET /v1/customization`, `GET /v1/files/{sha256}`,
    /// `PUT /v1/devices/self/customization/status` and the live channel's
    /// `customization_changed` notice, served from `source`.
    pub fn with_customization(self, source: impl CustomizationSource) -> Self {
        HostApi {
            customization: Some(Arc::new(source)),
            ..self
        }
    }

    /// The same API with other limits.
    pub fn with_limits(self, limits: HostLimits) -> Self {
        HostApi { limits, ..self }
    }

    /// The same API with `POST /v1/pair`, which adds devices to
    /// `pairing.devices` while `pairing.window` is open. Pair it with a
    /// [`DeviceAuth`](crate::DeviceAuth) over the same store.
    pub fn with_pairing(self, pairing: Pairing) -> Self {
        HostApi {
            pairing: Some(pairing),
            ..self
        }
    }
}

#[derive(Clone)]
struct AppState {
    library: Arc<dyn HostLibrary>,
    cache_dir: Arc<Path>,
    /// Bounds concurrent decodes: each one holds a whole image in memory.
    resize_permits: Arc<Semaphore>,
    /// Snapshots being built or sent (see [`HostLimits::max_snapshots`]).
    snapshot_permits: Arc<Semaphore>,
    /// Audio bodies open (see [`HostLimits::max_audio_streams`]).
    audio_permits: Arc<Semaphore>,
    /// The paired devices, when the host pairs (see [`HostApi::pairing`]).
    devices: Option<Arc<DeviceStore>>,
    /// The pairing window, when the host pairs.
    window: Option<Arc<PairingWindow>>,
    /// What the host shows its devices, when it does.
    customization: Option<Arc<dyn CustomizationSource>>,
    /// Customization files being read and sent (see [`FILE_PERMITS`]).
    file_permits: Arc<Semaphore>,
    /// When each device's name last changed (see
    /// [`HostLimits::rename_interval`]).
    renames: Arc<RenameLimiter>,
}

/// Holds back a device's name changes that come sooner than
/// [`HostLimits::rename_interval`] after its last one.
struct RenameLimiter {
    interval: Duration,
    /// Device id to its last change. Entries older than the interval are
    /// dropped as new ones come, so it holds only recent renamers.
    last: Mutex<HashMap<String, Instant>>,
}

impl RenameLimiter {
    fn new(interval: Duration) -> Self {
        RenameLimiter {
            interval,
            last: Mutex::new(HashMap::new()),
        }
    }

    fn last(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        self.last.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether `device` may change its name at `now`, and if so, records
    /// that it did.
    fn take(&self, device: &str, now: Instant) -> bool {
        let mut last = self.last();
        if last
            .get(device)
            .is_some_and(|&at| now.saturating_duration_since(at) < self.interval)
        {
            return false;
        }
        last.retain(|_, &mut at| now.saturating_duration_since(at) < self.interval);
        last.insert(device.to_owned(), now);
        true
    }

    /// How long until `device` may change its name again after `now`.
    fn retry_after(&self, device: &str, now: Instant) -> Duration {
        self.last().get(device).map_or(Duration::ZERO, |&at| {
            self.interval
                .saturating_sub(now.saturating_duration_since(at))
        })
    }
}

/// How many images may be decoded and resized at once.
const RESIZE_PERMITS: usize = 2;

/// How many customization files may be checked and sent at once, across all
/// devices. Each counts until its body is sent or dropped.
const FILE_PERMITS: usize = 4;

/// The host API. Authentication wraps every route and the fallback, so an
/// unknown path answers 401 to a request without a valid token, not 404.
/// `POST /v1/pair` and `POST /v1/pair/wait`, when [`HostApi::pairing`] is
/// set, are the only routes outside it.
///
/// Layers, outermost first: the body size check (413), the response timeout
/// (503), authentication (401), the device's presence hold (with pairing:
/// see [`DeviceStore::presence`]), then the in-flight limit (503), so a
/// request without a valid token never takes a permit. The snapshot and audio limits
/// are taken in their handlers. The pairing routes have the body size check
/// and a timeout of their own, long enough for the user to confirm.
pub fn router(api: HostApi) -> Router {
    let downloads = DownloadsLimits::new(&api.limits);
    let v1 = Router::new()
        // Replication: a client mirrors the catalog from these.
        .route("/sync/state", get(sync_state))
        .route("/sync/snapshot", get(snapshot))
        .route("/sync/changes", get(changes))
        // Content any client fetches, addressed by track id or image hash.
        .route("/tracks/{id}/audio", get(track_audio))
        .route("/artwork/{hash}", get(artwork))
        // A paired device forgetting the host.
        .route("/devices/self", put(device_hello).delete(unpair_self))
        .route("/devices/self/reconnect", post(reconnect_self))
        .route("/devices/self/sync", put(device_synced))
        .route("/devices/self/live", get(device_live))
        // Customization: what the device shows, and the files it needs.
        .route("/customization", get(customization))
        .route("/files/{sha256}", get(customization_file))
        .route(
            "/devices/self/customization/status",
            put(customization_status),
        )
        // Offline downloads: what the device should hold, and what it does.
        .route(
            "/devices/self/downloads/plan",
            get(download_plan).merge(downloads.wrap(patch(edit_download_plan))),
        )
        .route("/devices/self/downloads", downloads.wrap(put(report_held)))
        // The listening history, shared by the host and its devices.
        .route(
            "/listens",
            get(listens).merge(
                post(add_listens)
                    .layer(DefaultBodyLimit::max(api.limits.max_listens_body_bytes))
                    .layer(middleware::from_fn_with_state(
                        BodyLimits::flat(api.limits.max_listens_body_bytes),
                        limits::limit_body,
                    )),
            ),
        )
        .method_not_allowed_fallback(method_not_allowed);
    artwork::sweep_stale_temp_files(&api.cache_dir);
    let limits = api.limits;
    let state = AppState {
        library: Arc::clone(&api.library),
        cache_dir: api.cache_dir.into(),
        resize_permits: Arc::new(Semaphore::new(RESIZE_PERMITS)),
        snapshot_permits: Arc::new(Semaphore::new(limits.max_snapshots)),
        audio_permits: Arc::new(Semaphore::new(limits.max_audio_streams)),
        devices: api.pairing.as_ref().map(|p| Arc::clone(&p.devices)),
        window: api.pairing.as_ref().map(|p| Arc::clone(&p.window)),
        renames: Arc::new(RenameLimiter::new(limits.rename_interval)),
        customization: api.customization,
        file_permits: Arc::new(Semaphore::new(FILE_PERMITS)),
    };
    let in_flight = Arc::new(Semaphore::new(limits.max_in_flight));
    let mut app = Router::new()
        .nest("/v1", v1)
        .fallback(not_found)
        .with_state(state)
        .layer(middleware::from_fn_with_state(
            in_flight,
            limits::limit_in_flight,
        ));
    if let Some(pairing) = &api.pairing {
        app = app.layer(middleware::from_fn_with_state(
            pairing.devices.presence().clone(),
            presence::hold_while_in_flight,
        ));
    }
    let mut app = app
        .layer(middleware::from_fn_with_state(api.auth, require_auth))
        .layer(middleware::from_fn_with_state(
            limits.response_timeout,
            limits::limit_time,
        ));
    if let Some(pairing) = api.pairing {
        // The question gives up on the user after `confirm_timeout`; the
        // rest covers the library and store calls around it.
        let timeout = pairing.window.config().confirm_timeout + limits.response_timeout;
        let pair_route = Router::new()
            // Other methods answer 401 like an unknown path, so they don't
            // reveal that pairing is set up.
            .route("/v1/pair", post(pair).fallback(|| async { unauthorized() }))
            .route(
                "/v1/pair/wait",
                post(pair_wait).fallback(|| async { unauthorized() }),
            )
            .with_state(PairState {
                pairing,
                library: api.library,
            })
            .layer(middleware::from_fn_with_state(timeout, limits::limit_time));
        app = app.merge(pair_route);
    }
    app.layer(DefaultBodyLimit::max(limits.max_body_bytes))
        .layer(middleware::from_fn_with_state(
            BodyLimits {
                max_bytes: limits.max_body_bytes,
                downloads_max_bytes: limits.max_downloads_body_bytes,
                listens_max_bytes: limits.max_listens_body_bytes,
            },
            limits::limit_body,
        ))
}

/// The limits of the download routes that take a body, inside auth: their
/// larger body limit ([`HostLimits::max_downloads_body_bytes`], replacing
/// the router's [`DefaultBodyLimit`] for them), and one count of requests at
/// once across them ([`HostLimits::max_downloads_requests`]), taken before
/// the body is read.
struct DownloadsLimits {
    max_body_bytes: usize,
    permits: Arc<Semaphore>,
}

impl DownloadsLimits {
    fn new(limits: &HostLimits) -> Self {
        DownloadsLimits {
            max_body_bytes: limits.max_downloads_body_bytes,
            permits: Arc::new(Semaphore::new(limits.max_downloads_requests)),
        }
    }

    fn wrap(&self, route: MethodRouter<AppState>) -> MethodRouter<AppState> {
        route
            .layer(DefaultBodyLimit::max(self.max_body_bytes))
            .layer(middleware::from_fn_with_state(
                BodyLimits::flat(self.max_body_bytes),
                limits::limit_body,
            ))
            .layer(middleware::from_fn_with_state(
                Arc::clone(&self.permits),
                limits::limit_in_flight,
            ))
    }
}

#[derive(Clone)]
struct PairState {
    pairing: Pairing,
    library: Arc<dyn HostLibrary>,
}

/// `POST /v1/pair`: claims the pairing window with its secret. The host asks
/// the user "Pair <name>?" at once, and the device waits for the answer with
/// `POST /v1/pair/wait` ([`pair_wait`]).
///
/// - 202 with a [`PairClaimResponse`](spiral_sync::PairClaimResponse): the
///   attempt to wait for, and the host's nonce for the check code. The
///   device shows the code only once it has this.
/// - 401 for anything but a well-formed request with the right secret, in
///   every window state: closed, expired, a wrong secret, a malformed body,
///   a wrong content type or a name that is empty once cleaned. Without the
///   secret, nothing tells the window's states apart, and nothing closes it.
/// - 403 `contested` for the right secret while another claim with it is
///   being confirmed: someone else has the code. The window closes, the
///   question is dropped, and the first claim is refused as `contested` too.
/// - 413 from the body size limit, as on every route.
///
/// The right secret spends the window whatever happens next: it closes
/// once the user answers and, after an approval, once the device is stored
/// (see [`CloseReason`](crate::CloseReason)).
async fn pair(
    State(state): State<PairState>,
    body: Result<Json<PairRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    // Anything but a well-formed request with the right secret is 401,
    // whatever state the window is in, so a request without the secret
    // can't tell closed from open from confirming. Only the body size limit
    // (413) answers differently, and it doesn't depend on the window.
    let request = match pair_body(body) {
        Ok(request) => request,
        Err(response) => return Ok(*response),
    };
    let Some(name) = clean_device_name(&request.device_name) else {
        return Ok(unauthorized());
    };
    match state.pairing.claim(&request, name) {
        Ok(claimed) => Ok((StatusCode::ACCEPTED, Json(claimed)).into_response()),
        Err(ClaimError::Closed | ClaimError::WrongSecret) => Ok(unauthorized()),
        // Only a holder of the secret gets here.
        Err(ClaimError::Contested) => Err(ApiError::PairRefused(PairRefusedReason::Contested)),
    }
}

/// A pairing request's JSON body, or the answer to give: 413 for a body over
/// the limit and 401 for anything else malformed.
fn pair_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, Box<Response>> {
    match body {
        Ok(Json(body)) => Ok(body),
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => Err(Box::new(
            error_response(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"),
        )),
        Err(_) => Err(Box::new(unauthorized())),
    }
}

/// `POST /v1/pair/wait`: waits for the user's answer to a claim, with the
/// secret again and the attempt id from the claim's answer
/// ([`PairWaitRequest`]).
///
/// - 200 with a [`PairResponse`] once approved and stored. A device is
///   stored only by a pairing that answers 200 (or whose handler was
///   dropped after building that answer): a refused one leaves no row.
/// - 401 for a malformed body, a wrong secret, or a secret with no claim or
///   an unknown attempt once the window has moved on: the same 401 as for
///   anything else without a token.
/// - 403 with a [`PairRefused`] body when the user declines (`declined`),
///   doesn't answer within
///   [`confirm_timeout`](crate::PairingConfig::confirm_timeout)
///   (`timed_out`), the host closes or reopens the window first
///   (`window_closed`, at once rather than at the timeout), or another
///   request presented the secret (`contested`). The right secret with
///   another attempt id, while the claim confirms, is such a request.
///   `timed_out` also answers a wait that came after
///   [`wait_timeout`](crate::PairingConfig::wait_timeout).
/// - 409 for an attempt that already has a request waiting.
/// - 413 from the body size limit, as on every route.
///
/// The secret marks the connection trusted while it waits, so the
/// untrusted-connection timeout doesn't cut it off while the user decides.
/// If the pairing then fails for any reason, the connection loses the trust
/// this gave it and is closed once the answer has gone out (with
/// `Connection: close` on HTTP/1): it holds no token, so it must not keep a
/// slot that only trusted connections get. A connection a valid token
/// already trusted keeps its trust and stays open. A wait that disconnects
/// drops the question, and the window closes as
/// [`CloseReason::DeviceLeft`](crate::CloseReason::DeviceLeft).
async fn pair_wait(
    State(state): State<PairState>,
    trust: Option<Extension<ConnectionTrust>>,
    version: Version,
    body: Result<Json<PairWaitRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let request = match pair_body(body) {
        Ok(request) => request,
        Err(response) => return Ok(*response),
    };
    let attach = match state
        .pairing
        .window
        .wait_for(&request.secret, &request.attempt)
    {
        Ok(attach) => attach,
        Err(WaitError::Unknown) => return Ok(unauthorized()),
        Err(WaitError::Contested) => {
            return Err(ApiError::PairRefused(PairRefusedReason::Contested))
        }
        Err(WaitError::AlreadyWaiting) => {
            return Ok(error_response(
                StatusCode::CONFLICT,
                "this pairing already has a request waiting",
            ))
        }
    };
    // The secret is the proof; the peer's address never is. The guard
    // takes the trust back unless the pairing succeeds, including when this
    // handler is dropped (the response timeout, or the client went away).
    let mut trust = TrustedForPairing::new(trust.map(|Extension(trust)| trust));
    let mut response = match wait_and_issue(&state, attach).await {
        Ok(response) => {
            trust.keep();
            return Ok(response);
        }
        Err(e) => e.into_response(),
    };
    if trust.close() && version <= Version::HTTP_11 {
        response
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
    }
    Ok(response)
}

/// Waits for the answer to a claim, and stores the device if the user
/// approved.
async fn wait_and_issue(
    state: &PairState,
    attach: crate::pairing::Attach,
) -> Result<Response, ApiError> {
    let (waiter, outcome) = oneshot::channel();
    // Fails only once the claim's task has given up on a wait: it came
    // after the wait timeout.
    if attach.send(waiter).is_err() {
        return Err(ApiError::PairRefused(PairRefusedReason::TimedOut));
    }
    // Dropping `outcome` (this handler dropped) tells the claim's task the
    // device left.
    let Approved {
        approval,
        name,
        install_id,
    } = outcome
        .await
        .map_err(|_| ApiError::PairRefused(PairRefusedReason::WindowClosed))?
        .map_err(ApiError::PairRefused)?;
    let library_id = state.library.host_state().await?.library_id;
    // No await from here to the response, so a handler dropped by the
    // request timeout or a disconnect is dropped before the device is
    // stored (the approval closes the window as failed) or after its
    // response exists, never in between. `store` adds the device and closes
    // the window as paired under the window's lock, so a window closed,
    // reopened or contested meanwhile stores nothing. One SQLite insert, on
    // this thread.
    let devices = &state.pairing.devices;
    let issued = approval
        .store(|| devices.issue(&name, install_id.as_ref()))
        .map_err(|e| match e {
            StoreError::Refused(reason) => {
                tracing::info!(device = %name, ?reason, "the pairing window closed before the device was stored");
                ApiError::PairRefused(reason)
            }
            StoreError::Failed(e) => ApiError::Library(HostLibraryError::storage(e)),
        })?;
    tracing::info!(
        device = %issued.device.name,
        id = %issued.device.id,
        replaced = issued.replaced,
        "device paired"
    );
    Ok(Json(PairResponse {
        device_id: issued.device.id,
        token: issued.token,
        library_id,
        host_name: state.pairing.host_name.clone(),
    })
    .into_response())
}

/// The trust a pairing request gave its connection on the strength of the
/// secret. Unless [`keep`](Self::keep) is called, it is taken back and the
/// connection closed after its response, on [`close`](Self::close) or drop.
/// A connection that was trusted already (a paired device pairing again)
/// was given nothing, so nothing is taken back.
struct TrustedForPairing {
    /// The trust this granted, if any.
    granted: Option<ConnectionTrust>,
}

impl TrustedForPairing {
    fn new(trust: Option<ConnectionTrust>) -> Self {
        let granted = trust.filter(|trust| !trust.is_trusted());
        if let Some(trust) = &granted {
            trust.mark_trusted();
        }
        TrustedForPairing { granted }
    }

    /// The device paired: the connection keeps its trust.
    fn keep(&mut self) {
        self.granted = None;
    }

    /// Takes back the trust this granted, closing the connection after its
    /// response. `false` if it granted none: the connection was trusted
    /// already, or the transport has no [`ConnectionTrust`].
    fn close(&mut self) -> bool {
        match self.granted.take() {
            Some(trust) => {
                trust.close_after_response();
                true
            }
            None => false,
        }
    }
}

impl Drop for TrustedForPairing {
    fn drop(&mut self) {
        self.close();
    }
}

/// `PUT /v1/devices/self`: the calling device says what it is now, each
/// time it connects. The host takes the name it sends ([`DeviceHello`]),
/// and stores whether it supports downloads, its storage and its shape.
/// 204, 400 for a name with nothing visible in it, or 429 with
/// `Retry-After` for a change within [`HostLimits::rename_interval`] of the
/// device's last one. The name it has already is always 204. The other
/// fields are stored whatever happens to the name, 429 included.
async fn device_hello(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    body: Result<Json<DeviceHello>, JsonRejection>,
) -> Result<Response, ApiError> {
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    let Json(hello) = body.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    let name = clean_device_name(&hello.device_name)
        .ok_or_else(|| ApiError::BadRequest("the device name is empty".into()))?;
    let id = device.device_id;
    let now = Instant::now();
    let renames = Arc::clone(&state.renames);
    let renamed = blocking({
        let id = id.clone();
        move || {
            let renamed = devices
                .rename_if(&id, &name, || renames.take(&id, now))
                .map_err(HostLibraryError::storage)?;
            if renamed.is_some() {
                devices
                    .store_hello(
                        &id,
                        hello.supports_downloads,
                        hello.free_bytes,
                        hello.total_bytes,
                    )
                    .map_err(HostLibraryError::storage)?;
                devices
                    .store_shape(&id, hello.shape.as_ref())
                    .map_err(HostLibraryError::storage)?;
                devices
                    .store_capabilities(&id, hello.capabilities.as_ref())
                    .map_err(HostLibraryError::storage)?;
            }
            Ok(renamed)
        }
    })
    .await?;
    match renamed {
        None => Err(ApiError::NotFound),
        Some(Renamed::Held) => {
            let wait = state.renames.retry_after(&id, now);
            let mut response = error_response(
                StatusCode::TOO_MANY_REQUESTS,
                "the device's name changed too recently",
            );
            let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
            response
                .headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from(secs.max(1)));
            Ok(response)
        }
        Some(Renamed::Unchanged(_) | Renamed::Changed(_)) => {
            Ok(StatusCode::NO_CONTENT.into_response())
        }
    }
}

/// `PUT /v1/devices/self/sync`: the calling device holds the library up to
/// a rev ([`SyncCursor`]): it stored the changes or snapshot it fetched, or
/// `GET /v1/sync/state` showed nothing new. The host keeps when, and which
/// rev, for its UI (see [`DeviceStore::synced`]).
///
/// - 204 once noted.
/// - 409 when the cursor isn't this library's, or is past its latest rev:
///   the device holds another library, such as one the host has since
///   switched away from.
/// - 400 for a body that isn't a cursor; 404 for a host without pairing.
async fn device_synced(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    body: Result<Json<SyncCursor>, JsonRejection>,
) -> Result<Response, ApiError> {
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    let Json(cursor) = body.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    let host = state.library.host_state().await?;
    if cursor.library_id != host.library_id {
        return Err(ApiError::Conflict(
            "the device holds another library".into(),
        ));
    }
    if cursor.rev > host.rev {
        return Err(ApiError::Conflict(
            "the device is past this library's latest rev".into(),
        ));
    }
    let at_ms = now_ms();
    blocking(move || {
        devices
            .synced(&device.device_id, cursor.rev.0, at_ms)
            .map_err(HostLibraryError::storage)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /v1/devices/self/live`: the calling device's live channel, a
/// WebSocket it holds open for as long as it can. The device is connected
/// until it closes (see [`DeviceStore::presence`]).
///
/// The host pings, and drops a device that stops answering. It closes the
/// channel with 1008 once the device is revoked, and 1001 when it stops.
///
/// - 101 once upgraded.
/// - 400 or 426 for a request that isn't an HTTP/1.1 WebSocket upgrade.
/// - 404 for a host without pairing, or a token that names no paired device.
async fn device_live(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    stopping: Option<Extension<HostStopping>>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(e) => return Ok(error_response(e.status(), &e.body_text())),
    };
    // Subscribed before the hold, so a revoke in between isn't missed.
    let presence = devices.presence().subscribe();
    let hold = devices.presence().hold(&device.device_id);
    if !hold.is_holding() {
        return Err(ApiError::NotFound);
    }
    let sync = devices.sync_progress().reporter(&device.device_id);
    let plan = live::PlanEdits::new(devices.plan_edits.subscribe(), device.device_id);
    let customization =
        live::CustomizationChanges::new(state.customization.as_ref().map(|c| c.revisions()));
    Ok(upgrade
        .max_message_size(live::MAX_MESSAGE_BYTES)
        .max_frame_size(live::MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            let stopping = async {
                match stopping {
                    Some(Extension(stopping)) => stopping.wait().await,
                    // A lone connection has no server to stop.
                    None => std::future::pending().await,
                }
            };
            live::run(socket, hold, presence, sync, plan, customization, stopping).await;
        }))
}

/// `GET /v1/customization`: what the calling device should show, for what
/// its last hello said it renders.
async fn customization(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let source = state.customization.ok_or(ApiError::NotFound)?;
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    let capabilities = blocking(move || {
        devices
            .capabilities(&device.device_id)
            .map_err(HostLibraryError::storage)
    })
    .await?
    // A device that never said renders nothing.
    .unwrap_or_default();
    let response = custom::servable(source.customization(&capabilities).await?, &capabilities);
    let etag = HeaderValue::try_from(custom::etag(&response)).expect("hex makes a valid header");
    let mut response = if if_none_match(&headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Json(response).into_response()
    };
    response.headers_mut().insert(ETAG, etag);
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    Ok(response)
}

/// Files never change under their hash.
const FILE_CACHE_CONTROL: &str = "private, max-age=31536000, immutable";

/// `GET /v1/files/{sha256}`: a file a current slot names, within its kind's
/// limits and checked against its hash.
///
/// The file is opened once, hashed, and that same handle is streamed (see
/// [`file_body`]), so a file replaced after the check isn't what is sent,
/// and a whole file rewritten in place mid-send ends short. Devices still
/// hash every download and discard any that doesn't match.
///
/// A range request checks the whole file again, so every range of a 64 MiB
/// video costs a 64 MiB read. That is accepted rather than cached: devices
/// download each file whole into their cache and play it from there, so
/// they don't ask in ranges. Ranges work for any client that does, at that
/// cost, and the file permits bound how many such checks run at once.
async fn customization_file(
    State(state): State<AppState>,
    hash: Result<UrlPath<String>, PathRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    let source = state.customization.ok_or(ApiError::NotFound)?;
    let UrlPath(hash) = hash.map_err(|_| ApiError::NotFound)?;
    // A malformed hash names nothing, like an unknown one.
    let hash = FileHash::parse(&hash).ok_or(ApiError::NotFound)?;
    let file = source.file(&hash).await?.ok_or(ApiError::NotFound)?;
    let etag = HeaderValue::try_from(format!("\"{hash}\"")).expect("hex makes a valid header");
    let cache_control = HeaderValue::from_static(FILE_CACHE_CONTROL);
    if if_none_match(request.headers(), &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        response.headers_mut().insert(ETAG, etag);
        response.headers_mut().insert(CACHE_CONTROL, cache_control);
        return Ok(response);
    }
    let permit = limits::try_permit(&state.file_permits).ok_or(ApiError::Busy)?;
    let content_type = HeaderValue::try_from(file.media_type.as_str()).ok();
    let checked_hash = hash.clone();
    let checked = blocking(move || match custom::check_file(&file, &checked_hash) {
        Ok(opened) => Ok(Some(opened)),
        Err(FileError::Refused(reason)) => {
            tracing::warn!(hash = %checked_hash, %reason, "refused a customization file");
            Ok(None)
        }
        Err(FileError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(FileError::Io(e)) => Err(HostLibraryError::storage(e)),
    })
    .await?;
    let (opened, len) = checked.ok_or(ApiError::NotFound)?;
    // Streamed from the handle just hashed, with range requests, like audio.
    let mut response = file_body::file_response(opened, len, request.headers(), &etag, hash)
        .map_err(|e| ApiError::Library(HostLibraryError::storage(e)))?;
    let status = response.status();
    if status.is_success() || status == StatusCode::NOT_MODIFIED {
        if let Some(content_type) = content_type {
            response.headers_mut().insert(CONTENT_TYPE, content_type);
        }
        response.headers_mut().insert(ETAG, etag);
        response.headers_mut().insert(CACHE_CONTROL, cache_control);
    }
    Ok(limits::hold_until_sent(response, permit))
}

/// `PUT /v1/devices/self/customization/status`: how showing its
/// customization went, as the calling device reports it.
async fn customization_status(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    body: Result<Json<CustomizationStatus>, JsonRejection>,
) -> Result<Response, ApiError> {
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    if state.customization.is_none() {
        return Err(ApiError::NotFound);
    }
    let Json(status) = body.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    let status = custom::clean_status(status)
        .ok_or_else(|| ApiError::BadRequest("the status has too many slots".into()))?;
    blocking(move || {
        devices
            .store_customization_status(&device.device_id, &status)
            .map_err(HostLibraryError::storage)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The JSON body of a route with its own size limit. A body over the route's limit is 413, as
/// the size check before it would have said had the length been declared;
/// anything else malformed is 400.
fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, Box<Response>> {
    match body {
        Ok(Json(body)) => Ok(body),
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => Err(Box::new(
            error_response(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"),
        )),
        Err(rejection) => Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            &rejection.body_text(),
        ))),
    }
}

/// A plan with its `ETag`. Clients revalidate rather than reuse it unasked.
fn plan_response(plan: &spiral_sync::DownloadPlan) -> Response {
    let etag = HeaderValue::try_from(plan_etag(plan)).expect("hex makes a valid header");
    let mut response = Json(plan).into_response();
    response.headers_mut().insert(ETAG, etag);
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    response
}

/// `GET /v1/devices/self/downloads/plan`: the calling device's
/// [`DownloadPlan`](spiral_sync::DownloadPlan), with an `ETag`.
///
/// - 200 with the plan; the default (auto off, no overrides) until anyone
///   edits it.
/// - 304 when `If-None-Match` names the plan's current tag.
/// - 404 for a host without pairing, or a token that names no paired device.
async fn download_plan(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    let plan = blocking(move || {
        devices
            .download_plan(&device.device_id)
            .map_err(HostLibraryError::storage)
    })
    .await?
    .ok_or(ApiError::NotFound)?;
    let etag = HeaderValue::try_from(plan_etag(&plan)).expect("hex makes a valid header");
    if if_none_match(&headers, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        response.headers_mut().insert(ETAG, etag);
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
        return Ok(response);
    }
    Ok(plan_response(&plan))
}

/// `PATCH /v1/devices/self/downloads/plan`: the calling device's own edits
/// ([`PlanPatch`]), applied in order. Answers 200 with the whole plan after
/// them and its `ETag`, as `GET` would.
///
/// An edit time ahead of the host's clock counts as the host's time now.
/// Switching off with `keep` pins the tracks the host last heard the device
/// holds (`PUT /v1/devices/self/downloads`), so report before switching.
/// 400 for a body that isn't a patch, 413 for one over
/// [`HostLimits::max_downloads_body_bytes`], 404 as for `GET`.
async fn edit_download_plan(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    body: Result<Json<PlanPatch>, JsonRejection>,
) -> Result<Response, ApiError> {
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    let patch = match json_body(body) {
        Ok(patch) => patch,
        Err(response) => return Ok(*response),
    };
    let at_ms = now_ms();
    let plan = blocking(move || {
        devices
            .edit_download_plan(&device.device_id, &patch.edits, at_ms)
            .map_err(HostLibraryError::storage)
    })
    .await?
    .ok_or(ApiError::NotFound)?;
    Ok(plan_response(&plan))
}

/// `PUT /v1/devices/self/downloads`: what the calling device holds now
/// ([`HeldReport`]). Answers 200 with a
/// [`HeldReportResponse`]:
///
/// - a delta is applied to the host's copy and the result hashed: `ok` if
///   it matches the delta's hash, and the copy is kept; `inventory_needed`
///   if not, and the copy is left as it was. The device then sends an
///   inventory.
/// - an inventory replaces the host's copy: `ok`.
///
/// 400 for a body that isn't a report, 413 for one over
/// [`HostLimits::max_downloads_body_bytes`], 404 as for the plan.
async fn report_held(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    body: Result<Json<HeldReport>, JsonRejection>,
) -> Result<Response, ApiError> {
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    let report = match json_body(body) {
        Ok(report) => report,
        Err(response) => return Ok(*response),
    };
    let answer = blocking(move || {
        let answer = devices
            .report_held(&device.device_id, &report)
            .map_err(HostLibraryError::storage)?;
        if answer == Some(HeldReportResponse::Ok) {
            devices.transfers().confirmed(&device.device_id);
            devices
                .synced_downloads(&device.device_id, now_ms())
                .map_err(HostLibraryError::storage)?;
        }
        Ok(answer)
    })
    .await?
    .ok_or(ApiError::NotFound)?;
    Ok(Json(answer).into_response())
}

/// `POST /v1/devices/self/reconnect`: the calling device, already paired,
/// scanned the host's open code to find it again ([`ReconnectRequest`]).
/// 204 closes the code as reconnected, naming the device, so the host's UI
/// can say so. 410 when that code isn't open any more (it expired, another
/// code replaced it, or it is confirming a pairing), or for a wrong secret.
/// The right secret while a pairing confirms means someone else has the
/// code too: the window closes as contested, and the answer is still 410.
/// Nothing is paired either way.
async fn reconnect_self(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    body: Result<Json<ReconnectRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let window = state.window.ok_or(ApiError::NotFound)?;
    let Json(request) = body.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    match window.reconnect(&request.secret, &device.device_id) {
        Ok(()) => {
            tracing::info!(id = %device.device_id, "a paired device scanned the code to reconnect");
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Err(_) => Ok(error_response(
            StatusCode::GONE,
            "that code isn't open any more",
        )),
    }
}

/// `DELETE /v1/devices/self`: the calling device unpairs itself, such as
/// when the user tells it to forget this host. It removes the device the
/// bearer token belongs to, and only that one: the id comes from the
/// token, never from the request. Its token stops working at once.
///
/// - 204 once removed. The connection is closed after the answer (with
///   `Connection: close` on HTTP/1), as for a revoked device's next request.
/// - 404 when the token is valid but names no paired device: a development
///   token, or a host without pairing.
/// - 401 without a valid token, as on every route.
async fn unpair_self(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    trust: Option<Extension<ConnectionTrust>>,
    version: Version,
) -> Result<Response, ApiError> {
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    let id = device.device_id;
    let removed = blocking(move || {
        let removed = devices.revoke(&id).map_err(HostLibraryError::storage)?;
        if removed {
            tracing::info!(id = %id, "a device unpaired itself");
        }
        Ok(removed)
    })
    .await?;
    if !removed {
        return Err(ApiError::NotFound);
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Some(Extension(trust)) = trust {
        trust.close_after_response();
        if version <= Version::HTTP_11 {
            response
                .headers_mut()
                .insert(CONNECTION, HeaderValue::from_static("close"));
        }
    }
    Ok(response)
}

async fn sync_state(State(state): State<AppState>) -> Result<Response, ApiError> {
    Ok(Json(state.library.host_state().await?).into_response())
}

/// The whole catalog, built in memory. At most
/// [`HostLimits::max_snapshots`] exist at once, from the start of the build
/// until the body is sent or dropped.
async fn snapshot(State(state): State<AppState>) -> Result<Response, ApiError> {
    let permit = limits::try_permit(&state.snapshot_permits).ok_or(ApiError::Busy)?;
    let library = Arc::clone(&state.library);
    // The build runs in its own task holding the permit. A request that
    // times out drops this handler, but the library may still be reading
    // (on a blocking thread, say), and the permit must stay taken until it
    // stops.
    let build = tokio::spawn(async move {
        let response = library
            .snapshot()
            .await
            .map(|snapshot| Json(snapshot).into_response());
        (response, permit)
    });
    let (response, permit) = build.await.map_err(HostLibraryError::storage)?;
    Ok(limits::hold_until_sent(response?, permit))
}

#[derive(Deserialize)]
struct ChangesQuery {
    library_id: String,
    since: u64,
}

async fn changes(
    State(state): State<AppState>,
    query: Result<Query<ChangesQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(query) = query.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    if query.library_id.is_empty() {
        return Err(ApiError::BadRequest("library_id must not be empty".into()));
    }
    let cursor = SyncCursor {
        library_id: LibraryId::new(query.library_id),
        rev: Rev(query.since),
    };
    Ok(Json(state.library.changes(&cursor).await?).into_response())
}

/// `GET /v1/listens?epoch=&after=&last=`: the next page of the listening history
/// ([`ListensPage`](spiral_sync::ListensPage)) after the one the device last
/// stored ([`ListensQuery`]).
async fn listens(
    State(state): State<AppState>,
    query: Result<Query<ListensQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(query) = query.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    Ok(Json(state.library.listens(&query).await?).into_response())
}

/// `POST /v1/listens`: listens the calling device recorded
/// ([`ListenUpload`]), safe to send again. The device is the one the token
/// names, whatever the body says.
///
/// - 200 with a [`ListenUploadResponse`](spiral_sync::ListenUploadResponse):
///   the device is done with all of them.
/// - 400 for a body that isn't an upload, or holds more than
///   [`MAX_UPLOAD_LISTENS`]; 413 for one over
///   [`HostLimits::max_listens_body_bytes`].
/// - 404 for a host without pairing, or a token that names no paired device.
/// - 409 when the listens are another library's. The device keeps them.
async fn add_listens(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    body: Result<Json<ListenUpload>, JsonRejection>,
) -> Result<Response, ApiError> {
    let devices = state.devices.ok_or(ApiError::NotFound)?;
    let upload = match json_body(body) {
        Ok(upload) => upload,
        Err(response) => return Ok(*response),
    };
    if upload.listens.len() > MAX_UPLOAD_LISTENS {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_UPLOAD_LISTENS} listens at a time"
        )));
    }
    let device = blocking(move || {
        devices
            .listening_device(&device.device_id)
            .map_err(HostLibraryError::storage)
    })
    .await?
    .ok_or(ApiError::NotFound)?;
    let added = state.library.add_listens(&device, upload).await?;
    let response =
        added.ok_or_else(|| ApiError::Conflict("these listens are from another library".into()))?;
    Ok(Json(response).into_response())
}

/// A track's audio file as stored, with range requests. An unknown track, a
/// missing file and a file the library won't serve are the same 404, so the
/// answer says nothing about what is on disk.
///
/// Each response holds one of [`HostLimits::max_audio_streams`] until its
/// body is sent or dropped, so open files are bounded however slowly
/// clients read.
async fn track_audio(
    State(state): State<AppState>,
    Extension(device): Extension<AuthedDevice>,
    id: Result<UrlPath<String>, PathRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    let UrlPath(id) = id.map_err(|_| ApiError::NotFound)?;
    let permit = limits::try_permit(&state.audio_permits).ok_or(ApiError::Busy)?;
    let path = state
        .library
        .track_file(&id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let content_type = audio_content_type(&path);
    let whole = !request.headers().contains_key(RANGE);
    let mut response = serve_file(path, request).await?;
    if let Some(content_type) = content_type {
        if response.status().is_success() {
            response
                .headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
        }
    }
    if let Some(devices) = state.devices {
        if whole && response.status() == StatusCode::OK {
            response = devices.transfers().watch(&device.device_id, &id, response);
        }
    }
    Ok(limits::hold_until_sent(response, permit))
}

/// The `Content-Type` to send for audio whose guessed type players refuse.
/// `ServeFile` names `.m4a` `audio/m4a`, which is not a registered type, and
/// AVPlayer won't play a stream labelled with it. MPEG-4 audio (AAC or ALAC
/// in an MP4 container) is `audio/mp4` (RFC 4337). `None` keeps the guess.
fn audio_content_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "m4a" | "m4b" | "m4p" | "mp4" | "alac" => Some("audio/mp4"),
        _ => None,
    }
}

/// Serves `path` with `ServeFile`: ranges (`206`, `Content-Range`, `If-Range`)
/// and conditional requests. Its errors become our JSON ones: a file that
/// vanished since the lookup is 404, a read error 500, and any other (416 for
/// a range past the end, keeping its `Content-Range`) the same status.
async fn serve_file(path: PathBuf, request: Request) -> Result<Response, ApiError> {
    let Ok(response) = ServeFile::new(&path).oneshot(request).await;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Err(ApiError::NotFound);
    }
    if status.is_server_error() {
        return Err(ApiError::Library(HostLibraryError::storage(format!(
            "reading {} failed",
            path.display()
        ))));
    }
    if status.is_client_error() {
        let mut error = error_response(status, status.canonical_reason().unwrap_or("error"));
        if let Some(range) = response.headers().get(CONTENT_RANGE) {
            error.headers_mut().insert(CONTENT_RANGE, range.clone());
        }
        return Ok(error);
    }
    Ok(response.map(Body::new))
}

#[derive(Deserialize)]
struct ArtworkQuery {
    max: Option<String>,
}

/// Responses carry a bearer token's worth of access, so only the client may
/// cache them; the URL names content by hash, so they never change.
const ARTWORK_CACHE_CONTROL: &str = "private, max-age=31536000, immutable";

/// An image by content hash: the original, or with `?max=N` no larger than
/// the size N snaps up to (see [`artwork::snap_max`]). Never upscaled.
async fn artwork(
    State(state): State<AppState>,
    hash: Result<UrlPath<String>, PathRejection>,
    query: Result<Query<ArtworkQuery>, QueryRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    let Query(query) = query.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    let max = query
        .max
        .map(|max| artwork::snap_max(&max))
        .transpose()
        .map_err(|_| ApiError::BadRequest("max must be a positive integer".into()))?;
    let UrlPath(hash) = hash.map_err(|_| ApiError::NotFound)?;
    // A malformed hash names nothing, like an unknown one.
    if !is_artwork_hash(&hash) {
        return Err(ApiError::NotFound);
    }
    let original = state
        .library
        .artwork_original(&hash)
        .await?
        .ok_or(ApiError::NotFound)?;

    let size = match max {
        Some(max) => {
            let original = original.clone();
            let longer = blocking(move || Ok(artwork::longer_side(&original))).await?;
            // Unknown dimensions: the file isn't an image we can read, so
            // there is nothing to resize.
            longer.filter(|&longer| longer > max).map(|_| max)
        }
        None => None,
    };
    let etag = HeaderValue::try_from(match size {
        Some(size) => format!("\"{hash}-{size}\""),
        None => format!("\"{hash}-orig\""),
    })
    .expect("a hash and a number make a valid header");

    if if_none_match(request.headers(), &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        set_artwork_headers(response.headers_mut(), etag, None);
        return Ok(response);
    }

    let (path, mime) = match size {
        None => {
            let ArtworkOriginal { path, mime, .. } = original;
            (path, HeaderValue::try_from(mime).ok())
        }
        Some(size) => {
            let cache_dir = Arc::clone(&state.cache_dir);
            // Requests waiting here for the same image find it cached once
            // the first is done: `resized` checks the cache before decoding.
            let permit = Arc::clone(&state.resize_permits)
                .acquire_owned()
                .await
                .map_err(HostLibraryError::storage)?;
            // The decode holds the permit, not this handler: one that times
            // out leaves the decode running, and it still counts.
            let resized = blocking(move || {
                let _permit = permit;
                artwork::resized(&cache_dir, &hash, &original.path, size)
                    .map_err(HostLibraryError::Storage)
            })
            .await?;
            let mime = HeaderValue::from_static(resized.mime);
            match resized.body {
                ResizedBody::File(path) => (path, Some(mime)),
                ResizedBody::Bytes(bytes) => {
                    let mut response = Response::new(Body::from(bytes));
                    set_artwork_headers(response.headers_mut(), etag, Some(mime));
                    return Ok(response);
                }
            }
        }
    };
    let mut response = serve_file(path, request).await?;
    set_artwork_headers(response.headers_mut(), etag, mime);
    Ok(response)
}

fn set_artwork_headers(headers: &mut HeaderMap, etag: HeaderValue, mime: Option<HeaderValue>) {
    headers.insert(ETAG, etag);
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static(ARTWORK_CACHE_CONTROL),
    );
    if let Some(mime) = mime {
        headers.insert(CONTENT_TYPE, mime);
    }
}

/// Whether `If-None-Match` lists `etag` (or is `*`). Weak tags compare
/// equal to strong ones, as RFC 9110 has it for `If-None-Match`.
fn if_none_match(headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let etag = etag.as_bytes();
    headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag).as_bytes() == etag)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, HostLibraryError> + Send + 'static,
) -> Result<T, ApiError> {
    Ok(tokio::task::spawn_blocking(work)
        .await
        .map_err(HostLibraryError::storage)??)
}

async fn not_found() -> Response {
    ApiError::NotFound.into_response()
}

async fn method_not_allowed() -> Response {
    error_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
}

pub(crate) fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(ErrorBody { error: message })).into_response()
}

enum ApiError {
    BadRequest(String),
    /// 403 with a [`PairRefused`] body. Only for a device that presented
    /// the right pairing secret.
    PairRefused(PairRefusedReason),
    NotFound,
    /// 409: the request doesn't fit the library as it is now.
    Conflict(String),
    /// A route's own limit is reached: 503 with `Retry-After`.
    Busy,
    Library(HostLibraryError),
}

impl From<HostLibraryError> for ApiError {
    fn from(e: HostLibraryError) -> Self {
        ApiError::Library(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::BadRequest(message) => error_response(StatusCode::BAD_REQUEST, &message),
            ApiError::PairRefused(reason) => (
                StatusCode::FORBIDDEN,
                Json(PairRefused {
                    error: "pairing was not approved".into(),
                    reason,
                }),
            )
                .into_response(),
            ApiError::NotFound => error_response(StatusCode::NOT_FOUND, "not found"),
            ApiError::Conflict(message) => error_response(StatusCode::CONFLICT, &message),
            ApiError::Busy => limits::busy(),
            ApiError::Library(HostLibraryError::Unsupported) => {
                error_response(StatusCode::NOT_IMPLEMENTED, "not implemented")
            }
            ApiError::Library(e) => {
                // Storage details stay in the host's log: they can name paths
                // and schema, which a client has no use for.
                tracing::error!(error = %e, "host library request failed");
                error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
            }
        }
    }
}
