//! The router and its handlers.

use crate::admission::ConnectionTrust;
use crate::artwork::{self, ResizedBody};
use crate::auth::{require_auth, unauthorized, AuthedDevice, Authenticator};
use crate::devices::DeviceStore;
use crate::library::{is_artwork_hash, ArtworkOriginal, HostLibrary, HostLibraryError};
use crate::limits::{self, HostLimits};
use crate::pairing::{Answer, Claim, ClaimError, Pairing, PairingWindow, StoreError};
use crate::presence;
use axum::body::Body;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Extension, Path as UrlPath, Query, Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONNECTION, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_NONE_MATCH,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Version};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{middleware, Json, Router};
use serde::{Deserialize, Serialize};
use spiral_sync::{
    clean_device_name, pairing_check_code, DeviceHello, DeviceInstallId, LibraryId, PairRefused,
    PairRefusedReason, PairRequest, PairResponse, ReconnectRequest, Rev, SyncCursor,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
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
    /// Device pairing. Without it there is no `POST /v1/pair`, and that
    /// path answers 401 like any unknown one. With it,
    /// `PUT /v1/devices/self` takes the caller's name and
    /// `DELETE /v1/devices/self` removes the caller from its store.
    pub pairing: Option<Pairing>,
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
}

/// How many images may be decoded and resized at once.
const RESIZE_PERMITS: usize = 2;

/// The host API. Authentication wraps every route and the fallback, so an
/// unknown path answers 401 to a request without a valid token, not 404.
/// `POST /v1/pair`, when [`HostApi::pairing`] is set, is the one route
/// outside it.
///
/// Layers, outermost first: the body size check (413), the response timeout
/// (503), authentication (401), the device's presence hold (with pairing:
/// see [`DeviceStore::presence`]), then the in-flight limit (503), so a
/// request without a valid token never takes a permit. The snapshot and audio limits
/// are taken in their handlers. The pairing route has the body size check
/// and a timeout of its own, long enough for the user to confirm.
pub fn router(api: HostApi) -> Router {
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
        // The handler gives up on the user after `confirm_timeout`; the
        // rest covers the library and store calls around it.
        let timeout = pairing.window.config().confirm_timeout + limits.response_timeout;
        let pair_route = Router::new()
            // Other methods answer 401 like an unknown path, so they don't
            // reveal that pairing is set up.
            .route("/v1/pair", post(pair).fallback(|| async { unauthorized() }))
            .with_state(PairState {
                pairing,
                library: api.library,
            })
            .layer(middleware::from_fn_with_state(timeout, limits::limit_time));
        app = app.merge(pair_route);
    }
    app.layer(DefaultBodyLimit::max(limits.max_body_bytes))
        .layer(middleware::from_fn_with_state(
            limits.max_body_bytes,
            limits::limit_body,
        ))
}

#[derive(Clone)]
struct PairState {
    pairing: Pairing,
    library: Arc<dyn HostLibrary>,
}

/// `POST /v1/pair`: trades the pairing window's secret, and the user's
/// approval on the host, for a device id and token.
///
/// - 401 for anything but a well-formed request with the right secret, in
///   every window state: closed, expired, a wrong secret, a malformed body,
///   a wrong content type or a name that is empty once cleaned. Without the
///   secret, nothing tells the window's states apart. Only well-formed
///   wrong secrets count toward the window's cap.
/// - 409 for the secret that is being confirmed right now: another request
///   with it is waiting for the user. The secret is spent, so trying again
///   won't help: the host has to open a new window.
/// - 403 with a [`PairRefused`] body when the user declines (`declined`),
///   doesn't answer within
///   [`confirm_timeout`](crate::PairingConfig::confirm_timeout)
///   (`timed_out`), or the host closes or reopens the window first
///   (`window_closed`, at once rather than at the timeout). Only a request
///   with the right secret gets this far, so the reason tells nothing to
///   one without it.
/// - 200 with a [`PairResponse`] once approved and stored. A device is
///   stored only by a pairing that answers 200 (or whose handler was
///   dropped after building that answer): a refused one leaves no row.
/// - 413 from the body size limit, as on every route.
///
/// The right secret spends the window whatever happens next: it closes
/// once the user answers and, after an approval, once the device is stored
/// (see [`CloseReason`](crate::CloseReason)). It also marks the
/// connection trusted before asking the user, so the untrusted-connection
/// timeout doesn't cut it off while they decide. If the pairing then fails
/// for any reason, the connection loses the trust this gave it and is
/// closed once the answer has gone out (with `Connection: close` on
/// HTTP/1): it holds no token, so it must not keep a slot that only trusted
/// connections get. A connection a valid token already trusted keeps its
/// trust and stays open.
async fn pair(
    State(state): State<PairState>,
    trust: Option<Extension<ConnectionTrust>>,
    version: Version,
    body: Result<Json<PairRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    // Anything but a well-formed request with the right secret is 401,
    // whatever state the window is in, so a request without the secret
    // can't tell closed from open from confirming. Only the body size limit
    // (413) answers differently, and it doesn't depend on the window.
    let Json(request) = match body {
        Ok(body) => body,
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return Ok(error_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request body too large",
            ));
        }
        // Malformed bodies and empty names don't count toward the cap.
        Err(_) => return Ok(unauthorized()),
    };
    let Some(name) = clean_device_name(&request.device_name) else {
        return Ok(unauthorized());
    };
    let claim = match state.pairing.window.claim(&request.secret) {
        Ok(claim) => claim,
        Err(ClaimError::Closed | ClaimError::WrongSecret) => return Ok(unauthorized()),
        // Only a holder of the secret being confirmed gets here.
        Err(ClaimError::Busy) => {
            return Ok(error_response(
                StatusCode::CONFLICT,
                "another device is already pairing",
            ))
        }
    };
    // The secret is the proof; the peer's address never is. The guard
    // takes the trust back unless the pairing succeeds, including when this
    // handler is dropped (the response timeout, or the client went away).
    let mut trust = TrustedForPairing::new(trust.map(|Extension(trust)| trust));
    // Only now, with the secret checked: the code is a hash of it.
    let check_code = pairing_check_code(&request.secret, &request.nonce);
    let install_id = request.install_id;
    let mut response = match confirm_and_issue(&state, claim, name, check_code, install_id).await {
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

/// Asks the user about a device whose secret was accepted, and stores it if
/// they approve.
async fn confirm_and_issue(
    state: &PairState,
    claim: Claim,
    name: String,
    check_code: String,
    install_id: Option<DeviceInstallId>,
) -> Result<Response, ApiError> {
    tracing::info!(device = %name, "pairing secret accepted, asking the host to confirm");
    // Only a hint for the question: `issue` looks again as it stores, so a
    // change in between can't replace a device the user wasn't told about
    // without storing what `issue` decides.
    let replaces = match &install_id {
        Some(install_id) => state
            .pairing
            .devices
            .name_for_install_id(install_id)
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "couldn't look up the device this pairing replaces");
                None
            }),
        None => None,
    };
    let window = &state.pairing.window;
    let confirm_timeout = window.config().confirm_timeout;
    // The wait ends with the user's answer, at the timeout, or as soon as
    // the host closes or reopens the window: the device needn't wait out
    // the timeout for a window that is gone.
    let answer = tokio::select! {
        answered = tokio::time::timeout(confirm_timeout, state.pairing.confirm.confirm(&name, &check_code, replaces.as_deref())) => {
            match answered {
                Ok(true) => Answer::Approved,
                Ok(false) => Answer::Declined,
                Err(_) => Answer::TimedOut,
            }
        }
        () = claim.window_left() => Answer::WindowLeft,
    };
    // A refusal closes the window. An approval goes on only while the window
    // is still the one this secret opened, and keeps it busy until the
    // device is stored.
    let approval = claim.answer(answer).map_err(|reason| {
        tracing::info!(device = %name, ?reason, "pairing refused");
        ApiError::PairRefused(reason)
    })?;
    let library_id = state.library.host_state().await?.library_id;
    // No await from here to the response, so a handler dropped by the
    // request timeout or a disconnect is dropped before the device is
    // stored (the approval closes the window as failed) or after its
    // response exists, never in between. `store` adds the device and closes
    // the window as paired under the window's lock, so a window closed or
    // reopened meanwhile stores nothing. One SQLite insert, on this thread.
    let devices = &state.pairing.devices;
    let issued = approval
        .store(|| devices.issue(&name, install_id.as_ref()))
        .map_err(|e| match e {
            StoreError::WindowClosed => {
                tracing::info!(device = %name, "the host closed the pairing window before the device was stored");
                ApiError::PairRefused(PairRefusedReason::WindowClosed)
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
/// time it connects. The host takes the name it sends ([`DeviceHello`]).
/// 204, or 400 for a name with nothing visible in it.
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
    let renamed = blocking(move || {
        devices
            .rename(&id, &name)
            .map_err(HostLibraryError::storage)
    })
    .await?;
    if renamed.is_none() {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /v1/devices/self/reconnect`: the calling device, already paired,
/// scanned the host's open code to find it again ([`ReconnectRequest`]).
/// 204 closes the code as reconnected, naming the device, so the host's UI
/// can say so. 410 when that code isn't open any more (it expired, another
/// code replaced it, or it is confirming a pairing), or for a wrong secret,
/// which counts toward the window's cap. Nothing is paired either way.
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

/// A track's audio file as stored, with range requests. An unknown track, a
/// missing file and a file the library won't serve are the same 404, so the
/// answer says nothing about what is on disk.
///
/// Each response holds one of [`HostLimits::max_audio_streams`] until its
/// body is sent or dropped, so open files are bounded however slowly
/// clients read.
async fn track_audio(
    State(state): State<AppState>,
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
    let response = serve_file(path, request).await?;
    Ok(limits::hold_until_sent(response, permit))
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
