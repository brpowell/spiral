//! Running the router over TLS on a listener, or on a single stream.

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::response::Response;
use axum::serve::Listener;
use axum::Router;
use http_body::{Frame, SizeHint};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::service::TowerToHyperService;
use std::collections::HashMap;
use std::convert::Infallible;
use std::error::Error;
use std::fmt::Debug;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt;

/// Connection-level limits for [`serve_tls`]. Per-request limits live in the
/// router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeConfig {
    /// Open connections, handshaking ones included. A connection that
    /// arrives over the cap is closed at once rather than queued, so a flood
    /// fails fast instead of piling up behind slots that may never free.
    pub max_connections: usize,
    /// Open connections from one IP address, handshaking ones included, so
    /// one peer can't take every slot. Over it, that peer's new connections
    /// are closed at once. This only throttles: an address is never a reason
    /// to trust a request, and the router never sees it. A listener whose
    /// addresses have no IP (a Unix socket) gets only `max_connections`.
    pub max_connections_per_peer: usize,
    /// How long a peer gets to finish the TLS handshake.
    pub handshake_timeout: Duration,
    /// HTTP/1: how long a peer gets to send a request's headers. The clock
    /// also runs while a keep-alive connection waits for its next request.
    pub header_read_timeout: Duration,
    /// How long a connection may go with no request in flight, from the end
    /// of the handshake on, before it is asked to close (HTTP/2 GOAWAY). A
    /// request is in flight until its response body is done or dropped, so a
    /// long audio stream keeps its connection open.
    pub idle_timeout: Duration,
    /// HTTP/2: streams one connection may have open at once.
    pub http2_max_concurrent_streams: u32,
    /// HTTP/2: how often an idle connection is pinged. A peer that doesn't
    /// answer within the same interval is disconnected.
    pub http2_keep_alive_interval: Duration,
    /// After shutdown starts, how long in-flight requests get to finish
    /// before every connection is closed.
    pub drain_timeout: Duration,
}

impl Default for ServeConfig {
    fn default() -> Self {
        ServeConfig {
            max_connections: 64,
            max_connections_per_peer: 8,
            handshake_timeout: Duration::from_secs(10),
            header_read_timeout: Duration::from_secs(15),
            idle_timeout: Duration::from_secs(30),
            http2_max_concurrent_streams: 32,
            http2_keep_alive_interval: Duration::from_secs(30),
            drain_timeout: Duration::from_secs(10),
        }
    }
}

/// The IP address a listener's peer address carries, if any, for
/// [`ServeConfig::max_connections_per_peer`]. It only ever throttles.
pub trait PeerIp {
    fn peer_ip(&self) -> Option<IpAddr>;
}

impl PeerIp for SocketAddr {
    /// An IPv4-mapped IPv6 address counts as its IPv4 address.
    fn peer_ip(&self) -> Option<IpAddr> {
        Some(self.ip().to_canonical())
    }
}

#[cfg(unix)]
impl PeerIp for tokio::net::unix::SocketAddr {
    fn peer_ip(&self) -> Option<IpAddr> {
        None
    }
}

/// Serves `router` over TLS (1.3, as the identity's config allows) on every
/// connection `listener` accepts, until `shutdown` completes.
///
/// The host opens the listener; this crate never binds an address. Each
/// connection runs in its own task, so a slow handshake never holds up the
/// next accept. HTTP/2 or HTTP/1.1 is picked by ALPN: HTTP/1.1 unless the
/// client asked for `h2`. The limits are in [`ServeConfig`].
///
/// On shutdown it stops accepting, drops connections still handshaking,
/// asks the rest to close after their in-flight requests (HTTP/1 stops
/// keep-alive, HTTP/2 sends GOAWAY), and after
/// [`drain_timeout`](ServeConfig::drain_timeout) closes whatever is left.
///
/// The peer address is only logged and counted against the per-peer cap.
/// The router never sees it, so no request is trusted for where it comes
/// from.
pub async fn serve_tls<L>(
    mut listener: L,
    tls: Arc<rustls::ServerConfig>,
    router: Router,
    config: ServeConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) where
    L: Listener,
    L::Addr: PeerIp + Debug,
{
    let acceptor = TlsAcceptor::from(tls);
    let config = Arc::new(config);
    let slots = Arc::new(Semaphore::new(config.max_connections));
    let peers = PeerCounts::new(config.max_connections_per_peer);
    let (stop, stopped) = watch::channel(false);
    let mut connections = JoinSet::new();
    let mut at_capacity = false;
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            biased;
            () = &mut shutdown => break,
            // Reap finished connections so the set doesn't grow.
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            (io, peer) = listener.accept() => {
                let peer_slot = match peer.peer_ip() {
                    Some(ip) => match peers.try_acquire(ip) {
                        Some(slot) => Some(slot),
                        None => {
                            tracing::debug!(
                                ?peer,
                                "closed a connection over the per-peer limit"
                            );
                            continue;
                        }
                    },
                    None => None,
                };
                let Ok(slot) = slots.clone().try_acquire_owned() else {
                    if !at_capacity {
                        tracing::warn!(
                            max = config.max_connections,
                            "connection limit reached; closing new connections"
                        );
                        at_capacity = true;
                    }
                    tracing::debug!(?peer, "closed a connection over the limit");
                    continue;
                };
                at_capacity = false;
                connections.spawn(serve_tls_connection(
                    io,
                    format!("{peer:?}"),
                    acceptor.clone(),
                    router.clone(),
                    config.clone(),
                    stopped.clone(),
                    (slot, peer_slot),
                ));
            }
        }
    }

    drop(listener);
    let _ = stop.send(true);
    let drained = tokio::time::timeout(config.drain_timeout, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        tracing::warn!(
            open = connections.len(),
            "drain timed out; closing the remaining connections"
        );
        connections.shutdown().await;
    }
}

/// One connection: the handshake under its timeout, then HTTP until the peer
/// closes, the connection idles out, or shutdown asks it to finish. `_slots`
/// free the connection's places under the caps when the task ends, however
/// it ends.
async fn serve_tls_connection<IO>(
    io: IO,
    peer: String,
    acceptor: TlsAcceptor,
    router: Router,
    config: Arc<ServeConfig>,
    mut stopped: watch::Receiver<bool>,
    _slots: (OwnedSemaphorePermit, Option<PeerSlot>),
) where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let handshake = tokio::time::timeout(config.handshake_timeout, acceptor.accept(io));
    let tls = tokio::select! {
        result = handshake => match result {
            Ok(Ok(tls)) => tls,
            Ok(Err(e)) => {
                tracing::debug!(%peer, error = %e, "TLS handshake failed");
                return;
            }
            Err(_) => {
                tracing::debug!(%peer, "TLS handshake timed out");
                return;
            }
        },
        () = stopping(&mut stopped) => return,
    };

    let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
    let mut builder = auto::Builder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(config.header_read_timeout)
        .keep_alive(true);
    builder
        .http2()
        .timer(TokioTimer::new())
        .max_concurrent_streams(config.http2_max_concurrent_streams)
        .keep_alive_interval(config.http2_keep_alive_interval)
        .keep_alive_timeout(config.http2_keep_alive_interval);
    // ALPN already said which protocol this is. Pinning it also skips the
    // auto builder's preface sniff, which has no timeout of its own.
    let builder = if h2 {
        builder.http2_only()
    } else {
        builder.http1_only()
    };
    let (in_flight, mut requests) = watch::channel(0usize);
    let service = tracked(router, Arc::new(in_flight));
    let connection = builder.serve_connection(TokioIo::new(tls), TowerToHyperService::new(service));
    tokio::pin!(connection);

    let result = tokio::select! {
        result = connection.as_mut() => result,
        () = stopping(&mut stopped) => {
            connection.as_mut().graceful_shutdown();
            connection.await
        }
        () = idle(&mut requests, config.idle_timeout) => {
            tracing::debug!(%peer, "closing an idle connection");
            connection.as_mut().graceful_shutdown();
            connection.await
        }
    };
    if let Err(e) = result {
        tracing::debug!(%peer, error = %e, "connection ended with an error");
    }
}

/// Completes once shutdown starts (or the server is gone).
async fn stopping(stopped: &mut watch::Receiver<bool>) {
    let _ = stopped.wait_for(|stop| *stop).await;
}

/// Completes once no request has been in flight for `timeout`.
async fn idle(requests: &mut watch::Receiver<usize>, timeout: Duration) {
    loop {
        if requests.wait_for(|n| *n == 0).await.is_err() {
            return std::future::pending().await;
        }
        let busy = tokio::time::timeout(timeout, requests.wait_for(|n| *n > 0)).await;
        if busy.is_err() {
            return;
        }
    }
}

/// `router` with each request counted in `in_flight` from the moment it
/// arrives until its response body is finished or dropped.
fn tracked(
    router: Router,
    in_flight: Arc<watch::Sender<usize>>,
) -> impl tower::Service<
    Request<hyper::body::Incoming>,
    Response = Response,
    Error = Infallible,
    Future = impl Future<Output = Result<Response, Infallible>> + Send,
> + Clone {
    tower::service_fn(move |request: Request<hyper::body::Incoming>| {
        let stream = InFlight::start(in_flight.clone());
        let response = router.clone().oneshot(request);
        async move {
            let response = response.await?;
            Ok(response.map(|inner| {
                Body::new(TrackedBody {
                    inner,
                    _stream: stream,
                })
            }))
        }
    })
}

/// One request in flight; dropping it ends the count.
struct InFlight(Arc<watch::Sender<usize>>);

impl InFlight {
    fn start(count: Arc<watch::Sender<usize>>) -> Self {
        count.send_modify(|n| *n += 1);
        InFlight(count)
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

/// A response body that holds its request's [`InFlight`] until it's dropped.
struct TrackedBody {
    inner: Body,
    _stream: InFlight,
}

impl http_body::Body for TrackedBody {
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

/// Open connections per IP address.
struct PeerCounts {
    max: usize,
    open: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl PeerCounts {
    fn new(max: usize) -> Self {
        PeerCounts {
            max,
            open: Arc::default(),
        }
    }

    fn try_acquire(&self, ip: IpAddr) -> Option<PeerSlot> {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let count = open.get(&ip).copied().unwrap_or(0);
        if count >= self.max {
            return None;
        }
        open.insert(ip, count + 1);
        Some(PeerSlot {
            open: self.open.clone(),
            ip,
        })
    }
}

/// One connection's place under its peer's cap, given back on drop.
struct PeerSlot {
    open: Arc<Mutex<HashMap<IpAddr, usize>>>,
    ip: IpAddr,
}

impl Drop for PeerSlot {
    fn drop(&mut self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = open.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.ip);
            }
        }
    }
}

/// Serves `router` on one stream that is already connected, HTTP/1.1 or
/// HTTP/2, until the peer closes it. For transports where the host dials out
/// rather than listens, such as a USB link to a device. The stream is used
/// as it is: whatever secures it is the caller's.
pub async fn serve_connection<IO>(
    io: IO,
    router: Router,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    auto::Builder::new(TokioExecutor::new())
        .serve_connection(TokioIo::new(io), TowerToHyperService::new(router))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_slots_are_counted_per_address_and_given_back() {
        let peers = PeerCounts::new(2);
        let a: IpAddr = "192.168.1.10".parse().unwrap();
        let b: IpAddr = "192.168.1.11".parse().unwrap();
        let first = peers.try_acquire(a).unwrap();
        let _second = peers.try_acquire(a).unwrap();
        assert!(peers.try_acquire(a).is_none());
        let _other = peers.try_acquire(b).unwrap();
        drop(first);
        let _third = peers.try_acquire(a).unwrap();
        assert!(peers.try_acquire(a).is_none());
    }

    #[test]
    fn a_mapped_ipv4_address_is_the_same_peer() {
        let v4: SocketAddr = "192.168.1.10:5000".parse().unwrap();
        let mapped: SocketAddr = "[::ffff:192.168.1.10]:6000".parse().unwrap();
        assert_eq!(v4.peer_ip(), mapped.peer_ip());
    }
}
