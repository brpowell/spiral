//! Request limits: how long a handler may take to answer, how many requests
//! run at once, and how large a request body may be.
//!
//! Connection-level limits (handshakes, idle connections, how many there
//! are) belong to the listener; these work on requests, so they hold for any
//! transport the router is served on.

use crate::routes::error_response;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::header::{CONTENT_LENGTH, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use http_body::{Frame, SizeHint};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The router's request limits. [`HostLimits::default`] suits a host serving
/// a household's devices on a LAN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostLimits {
    /// How long a request may take to get its status and headers, auth
    /// included. Past it the answer is 503. The body is not timed: audio and
    /// large responses stream for as long as the client reads them.
    pub response_timeout: Duration,
    /// Authenticated requests being handled at once, across all routes. One
    /// more is answered 503 with `Retry-After` straight away, never queued.
    /// A request counts until its headers are sent, not while its body
    /// streams.
    pub max_in_flight: usize,
    /// Snapshots being built or sent at once. Each holds the whole catalog
    /// in memory until its body is sent or dropped. One more is 503.
    pub max_snapshots: usize,
    /// Audio responses open at once. Each holds an open file until its body
    /// is sent or dropped, so they are counted apart from `max_in_flight`
    /// and for their whole life. One more is 503.
    pub max_audio_streams: usize,
    /// The largest request body, in bytes, on every route but the download
    /// routes and `POST /v1/listens`. A request declaring a longer `Content-Length` is answered 413
    /// before it is read, and body extractors stop reading at this size.
    pub max_body_bytes: usize,
    /// The largest request body on the download routes
    /// (`PUT /v1/devices/self/downloads` and
    /// `PATCH /v1/devices/self/downloads/plan`), whose held-set inventory
    /// lists every track a device holds. The default fits a 100,000-track
    /// library with room to spare. Past `max_body_bytes`, a body is read
    /// only once its request has authenticated.
    pub max_downloads_body_bytes: usize,
    /// Download route requests being handled at once, across all devices.
    /// Each may hold a body of up to `max_downloads_body_bytes` in memory.
    /// One more is 503 with `Retry-After`, before its body is read.
    pub max_downloads_requests: usize,
    /// The largest request body on `POST /v1/listens`. The default fits a
    /// full upload ([`MAX_UPLOAD_LISTENS`](spiral_sync::MAX_UPLOAD_LISTENS))
    /// with room to spare.
    pub max_listens_body_bytes: usize,
    /// How soon after a device's name last changed it may change it again
    /// (`PUT /v1/devices/self`). A change sooner is answered 429 with
    /// `Retry-After`; the same name again is always fine. Every change
    /// tells the host's UI to reload its device list.
    pub rename_interval: Duration,
}

impl Default for HostLimits {
    fn default() -> Self {
        HostLimits {
            response_timeout: Duration::from_secs(30),
            max_in_flight: 128,
            max_snapshots: 2,
            // More than one device's downloads take, so there is always one to
            // play (see `ServeConfig::http2_max_concurrent_streams`).
            max_audio_streams: 64,
            max_body_bytes: 4 * 1024,
            max_downloads_body_bytes: 16 * 1024 * 1024,
            max_downloads_requests: 2,
            max_listens_body_bytes: 512 * 1024,
            rename_interval: Duration::from_secs(10),
        }
    }
}

/// Seconds a shed request is told to wait before trying again.
const RETRY_AFTER_SECS: &str = "1";

/// 503 with `Retry-After`: the host is at a limit, try again shortly.
pub(crate) fn busy() -> Response {
    let mut response = error_response(StatusCode::SERVICE_UNAVAILABLE, "busy");
    response
        .headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from_static(RETRY_AFTER_SECS));
    response
}

/// The paths whose bodies may be up to
/// [`HostLimits::max_downloads_body_bytes`].
pub(crate) const DOWNLOADS_PATHS: [&str; 2] = [
    "/v1/devices/self/downloads",
    "/v1/devices/self/downloads/plan",
];

/// The path whose body may be up to [`HostLimits::max_listens_body_bytes`].
pub(crate) const LISTENS_PATH: &str = "/v1/listens";

/// The body limits [`limit_body`] checks: `max_bytes` on every path but
/// [`DOWNLOADS_PATHS`], which get `downloads_max_bytes`, and
/// [`LISTENS_PATH`], which gets `listens_max_bytes`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BodyLimits {
    pub max_bytes: usize,
    pub downloads_max_bytes: usize,
    pub listens_max_bytes: usize,
}

impl BodyLimits {
    /// One limit for every path.
    pub fn flat(max_bytes: usize) -> Self {
        BodyLimits {
            max_bytes,
            downloads_max_bytes: max_bytes,
            listens_max_bytes: max_bytes,
        }
    }
}

/// Answers 413 to a request whose declared body is over its path's limit.
/// Bodies without a `Content-Length` are bounded where they are read, by
/// [`axum::extract::DefaultBodyLimit`].
///
/// Outside auth this lets a request to one of those paths declare up to its
/// larger limit, but nothing reads a body before auth: a request
/// without a valid token gets 401 with its body unread. Those routes
/// check their own limit again, inside auth.
pub(crate) async fn limit_body(
    State(limits): State<BodyLimits>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let max_bytes = if DOWNLOADS_PATHS.contains(&path) {
        limits.downloads_max_bytes.max(limits.max_bytes)
    } else if path == LISTENS_PATH {
        limits.listens_max_bytes.max(limits.max_bytes)
    } else {
        limits.max_bytes
    };
    if declared_length(request.headers()).is_some_and(|len| len > max_bytes as u64) {
        return error_response(StatusCode::PAYLOAD_TOO_LARGE, "request body too large");
    }
    next.run(request).await
}

fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers.get(CONTENT_LENGTH)?.to_str().ok()?.parse().ok()
}

/// Answers 503 when the inner service hasn't produced a response within the
/// limit. Only the response future is timed: once it resolves, its body is
/// returned untouched and streams for as long as it needs.
pub(crate) async fn limit_time(
    State(timeout): State<Duration>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    match tokio::time::timeout(timeout, next.run(request)).await {
        Ok(response) => response,
        Err(_) => {
            tracing::warn!(%method, %path, ?timeout, "request timed out");
            error_response(StatusCode::SERVICE_UNAVAILABLE, "timed out")
        }
    }
}

/// Holds one of `permits` while the inner service builds the response, and
/// sheds the request with [`busy`] when there is none.
pub(crate) async fn limit_in_flight(
    State(permits): State<Arc<Semaphore>>,
    request: Request,
    next: Next,
) -> Response {
    let Ok(_permit) = permits.try_acquire() else {
        return busy();
    };
    next.run(request).await
}

/// Takes a permit without waiting, or `None` when all are out.
pub(crate) fn try_permit(permits: &Arc<Semaphore>) -> Option<OwnedSemaphorePermit> {
    Arc::clone(permits).try_acquire_owned().ok()
}

/// Moves `guard` (a semaphore permit, a presence hold) into the response
/// body, so it is released when the body has been sent or is dropped (the
/// client went away), not when the handler returns.
pub(crate) fn hold_until_sent<G>(response: Response, guard: G) -> Response
where
    G: Send + Unpin + 'static,
{
    response.map(|inner| {
        Body::new(GuardBody {
            inner,
            _guard: guard,
        })
    })
}

/// A body that holds a guard for as long as it lives.
struct GuardBody<G> {
    inner: Body,
    _guard: G,
}

impl<G: Unpin> http_body::Body for GuardBody<G> {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_permit_lives_as_long_as_the_body() {
        let permits = Arc::new(Semaphore::new(1));
        let response = hold_until_sent(
            Response::new(Body::from("hello")),
            try_permit(&permits).unwrap(),
        );
        assert!(try_permit(&permits).is_none());
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(&bytes[..], b"hello");
        assert!(try_permit(&permits).is_some());
    }

    #[test]
    fn a_dropped_body_releases_its_permit() {
        let permits = Arc::new(Semaphore::new(1));
        let response = hold_until_sent(Response::new(Body::empty()), try_permit(&permits).unwrap());
        assert!(try_permit(&permits).is_none());
        drop(response);
        assert!(try_permit(&permits).is_some());
    }

    #[test]
    fn the_body_keeps_its_length() {
        let permits = Arc::new(Semaphore::new(1));
        let response = hold_until_sent(
            Response::new(Body::from("hello")),
            try_permit(&permits).unwrap(),
        );
        assert_eq!(http_body::Body::size_hint(response.body()).exact(), Some(5));
    }
}
