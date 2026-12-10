//! Running the router over TLS on a listener, or on a single stream.

use crate::admission::{Admission, ConnectionTrust, Limits, Ticket};
use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::response::Response;
use axum::serve::Listener;
use axum::Router;
use http_body::{Frame, SizeHint};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::service::TowerToHyperService;
use std::collections::HashMap;
use std::convert::Infallible;
use std::error::Error;
use std::fmt::{self, Debug};
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt;

/// Connection-level limits for [`serve_tls`]. Per-request limits live in the
/// router. [`validate`](Self::validate) says which values are allowed.
///
/// A connection is *untrusted* until a request on it authenticates (see
/// [`ConnectionTrust`]). Untrusted connections live in a small pool of their
/// own: when a newcomer needs room, an untrusted connection is closed (one
/// still in its TLS handshake first, then the oldest), so a peer without a
/// token can't hold slots against a paired device. Trusted connections are
/// never closed to make room; when every slot is trusted, newcomers are
/// refused. This makes a denial of service from the LAN harder, not
/// impossible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeConfig {
    /// Open connections, trusted or not, handshaking ones included.
    pub max_connections: usize,
    /// Untrusted connections. A value over `max_connections` counts as
    /// `max_connections`.
    pub max_untrusted_connections: usize,
    /// Untrusted connections from one peer address (IPv4-mapped IPv6
    /// counts as IPv4). Over it, that peer's own oldest untrusted connection
    /// is closed.
    /// The address only ever limits; it never grants trust, and the router
    /// never sees it. A listener whose addresses have no IP (a Unix socket)
    /// gets only the other limits.
    pub max_untrusted_per_peer: usize,
    /// Trusted connections one paired device (one token) may hold. Its next
    /// connection's request is answered 503 and the connection closed;
    /// other devices are unaffected. Without it, one token could take every
    /// slot, since trusted connections are never closed to make room.
    pub max_trusted_per_device: usize,
    /// How long a peer gets to finish the TLS handshake.
    pub handshake_timeout: Duration,
    /// How long a connection may stay untrusted after its handshake before
    /// it is closed.
    pub untrusted_timeout: Duration,
    /// HTTP/1: how long a peer gets to send a request's headers. The clock
    /// also runs while a keep-alive connection waits for its next request.
    pub header_read_timeout: Duration,
    /// How long a connection may go with no request in flight before it is
    /// asked to close (HTTP/2 GOAWAY). A request is in flight until its
    /// response body is done or dropped, so a long audio stream keeps its
    /// connection open while the client reads it.
    pub idle_timeout: Duration,
    /// How long the host waits on a peer that isn't taking what it sends
    /// before dropping the connection. It runs per response: from the time
    /// a response body hands over a chunk (or its head goes out) until the
    /// connection asks the body for the next one. A body still producing
    /// its next chunk doesn't count. It also runs while the socket refuses
    /// writes. HTTP/2 pings and other control frames are not progress.
    ///
    /// This catches peers that stop reading, by accident (a suspended app)
    /// or on purpose, such as an HTTP/2 client that never opens its flow
    /// control window. A client must take each chunk (files are sent in
    /// 64 KiB chunks) within this time. One that pauses an audio stream for
    /// longer must reconnect and resume with a `Range` request.
    pub write_stall_timeout: Duration,
    /// HTTP/2: streams one connection may have open at once. A device hands
    /// iOS hundreds of downloads and leaves it to this how many run at once:
    /// iOS opens a few connections and fills each (4 were seen).
    pub http2_max_concurrent_streams: u32,
    /// HTTP/2: how often an idle connection is pinged. A peer that doesn't
    /// answer within the same interval is disconnected.
    pub http2_keep_alive_interval: Duration,
    /// How long in-flight requests get to finish once a connection is asked
    /// to close (shutdown or idle) before it is dropped.
    pub drain_timeout: Duration,
}

impl Default for ServeConfig {
    fn default() -> Self {
        ServeConfig {
            max_connections: 64,
            max_untrusted_connections: 16,
            max_untrusted_per_peer: 8,
            max_trusted_per_device: 12,
            handshake_timeout: Duration::from_secs(10),
            untrusted_timeout: Duration::from_secs(10),
            header_read_timeout: Duration::from_secs(15),
            idle_timeout: Duration::from_secs(30),
            write_stall_timeout: Duration::from_secs(30),
            http2_max_concurrent_streams: 8,
            http2_keep_alive_interval: Duration::from_secs(30),
            drain_timeout: Duration::from_secs(10),
        }
    }
}

/// The longest duration [`ServeConfig`] accepts.
const MAX_DURATION: Duration = Duration::from_secs(24 * 60 * 60);
/// The most connections [`ServeConfig`] accepts.
const MAX_CONNECTIONS: usize = 1 << 20;

impl ServeConfig {
    /// Checks the limits: every count from 1 to 2^20 and every duration
    /// from 1 ms to 24 h.
    pub fn validate(&self) -> Result<(), InvalidServeConfig> {
        let invalid = |reason: String| Err(InvalidServeConfig(reason));
        for (name, value) in [
            ("max_connections", self.max_connections),
            ("max_untrusted_connections", self.max_untrusted_connections),
            ("max_untrusted_per_peer", self.max_untrusted_per_peer),
            ("max_trusted_per_device", self.max_trusted_per_device),
        ] {
            if !(1..=MAX_CONNECTIONS).contains(&value) {
                return invalid(format!(
                    "{name} must be 1 to {MAX_CONNECTIONS}, not {value}"
                ));
            }
        }
        if self.http2_max_concurrent_streams == 0 {
            return invalid("http2_max_concurrent_streams must be at least 1".into());
        }
        for (name, value) in [
            ("handshake_timeout", self.handshake_timeout),
            ("untrusted_timeout", self.untrusted_timeout),
            ("header_read_timeout", self.header_read_timeout),
            ("idle_timeout", self.idle_timeout),
            ("write_stall_timeout", self.write_stall_timeout),
            ("http2_keep_alive_interval", self.http2_keep_alive_interval),
            ("drain_timeout", self.drain_timeout),
        ] {
            if value < Duration::from_millis(1) || value > MAX_DURATION {
                return invalid(format!("{name} must be 1 ms to 24 h, not {value:?}"));
            }
        }
        Ok(())
    }
}

/// A [`ServeConfig`] that [`ServeConfig::validate`] rejects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidServeConfig(String);

impl fmt::Display for InvalidServeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid serve config: {}", self.0)
    }
}

impl Error for InvalidServeConfig {}

/// The IP address a listener's peer address carries, if any, for
/// [`ServeConfig::max_untrusted_per_peer`]. It only ever limits.
pub trait PeerIp {
    fn peer_ip(&self) -> Option<IpAddr>;
}

impl PeerIp for SocketAddr {
    fn peer_ip(&self) -> Option<IpAddr> {
        Some(self.ip())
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
/// client asked for `h2`. The limits are in [`ServeConfig`], and every
/// request carries its connection's [`ConnectionTrust`] in its extensions.
///
/// On shutdown it stops accepting, drops connections still handshaking,
/// asks the rest to close after their in-flight requests (HTTP/1 stops
/// keep-alive, HTTP/2 sends GOAWAY), and after
/// [`drain_timeout`](ServeConfig::drain_timeout) closes whatever is left.
/// It returns once every connection is closed. Work a handler handed to
/// another task (such as a blocking database read) may still be finishing.
///
/// The peer address is only logged and counted. The router never sees it,
/// so no request is trusted for where it comes from.
pub async fn serve_tls<L>(
    mut listener: L,
    tls: Arc<rustls::ServerConfig>,
    router: Router,
    config: ServeConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), InvalidServeConfig>
where
    L: Listener,
    L::Addr: PeerIp + Debug,
{
    config.validate()?;
    let acceptor = TlsAcceptor::from(tls);
    let config = Arc::new(config);
    let admission = Admission::new(Limits {
        total: config.max_connections,
        untrusted: config.max_untrusted_connections.min(config.max_connections),
        untrusted_per_peer: config.max_untrusted_per_peer,
        trusted_per_device: config.max_trusted_per_device,
    });
    let (stop, stopped) = watch::channel(false);
    let mut connections = JoinSet::new();
    let mut all_trusted = false;
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            biased;
            () = &mut shutdown => break,
            // Reap finished connections so the set doesn't grow.
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            (io, peer) = listener.accept() => {
                let Ok(ticket) = admission.admit(peer.peer_ip()) else {
                    if !all_trusted {
                        tracing::warn!(
                            max = config.max_connections,
                            "every connection slot is trusted; closing new connections"
                        );
                        all_trusted = true;
                    }
                    tracing::debug!(?peer, "closed a connection over the limit");
                    continue;
                };
                all_trusted = false;
                connections.spawn(serve_tls_connection(
                    io,
                    format!("{peer:?}"),
                    acceptor.clone(),
                    router.clone(),
                    config.clone(),
                    stopped.clone(),
                    ticket,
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
    Ok(())
}

/// Why a connection is being closed.
enum Close {
    /// Finish in-flight requests first, within the drain timeout.
    Gracefully,
    /// Drop it now.
    Now,
}

/// One connection: the handshake under its timeout, then HTTP until the
/// peer closes it or one of the limits does. `ticket` frees the
/// connection's slot when the task ends, however it ends.
async fn serve_tls_connection<IO>(
    io: IO,
    peer: String,
    acceptor: TlsAcceptor,
    router: Router,
    config: Arc<ServeConfig>,
    mut stopped: watch::Receiver<bool>,
    ticket: Ticket,
) where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let writes = Arc::new(WriteProgress::default());
    // Dropped with the io, wherever it ends up.
    let (open, mut closed) = oneshot::channel();
    let io = WatchedIo {
        inner: io,
        progress: writes.clone(),
        _open: open,
    };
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
        () = ticket.evicted() => return,
        () = stopping(&mut stopped) => return,
    };
    ticket.handshaken();
    let untrusted_until = Instant::now() + config.untrusted_timeout;

    let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
    let activity = Arc::new(Activity::new());
    let mut requests = activity.in_flight.subscribe();
    let service = tracked(
        router,
        activity.clone(),
        ticket.trust().clone(),
        HostStopping(stopped.clone()),
    );
    let service = TowerToHyperService::new(service);
    let io = TokioIo::new(tls);
    let (finish, finishing) = oneshot::channel();
    // ALPN already said which protocol this is. Pinning it also skips the
    // auto builder's preface sniff, which has no timeout of its own and
    // can't be pinned for connections that may upgrade.
    let mut connection: Pin<Box<dyn Future<Output = HttpResult> + Send>> = if h2 {
        let mut builder = auto::Builder::new(TokioExecutor::new()).http2_only();
        builder
            .http2()
            .timer(TokioTimer::new())
            .max_concurrent_streams(config.http2_max_concurrent_streams)
            .keep_alive_interval(config.http2_keep_alive_interval)
            .keep_alive_timeout(config.http2_keep_alive_interval);
        Box::pin(async move {
            let connection = builder.serve_connection(io, service);
            run_http(connection, finishing, |c| c.graceful_shutdown()).await
        })
    } else {
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(config.header_read_timeout)
            .keep_alive(true)
            .serve_connection(io, service)
            .with_upgrades();
        Box::pin(run_http(connection, finishing, |c| c.graceful_shutdown()))
    };

    let close = tokio::select! {
        result = connection.as_mut() => {
            if let Err(e) = result {
                tracing::debug!(%peer, error = %e, "connection ended with an error");
            }
            None
        }
        () = stopping(&mut stopped) => Some(Close::Gracefully),
        () = idle(&mut requests, config.idle_timeout) => {
            tracing::debug!(%peer, "closing an idle connection");
            Some(Close::Gracefully)
        }
        () = still_untrusted(ticket.trust(), untrusted_until) => {
            tracing::debug!(%peer, "closing a connection that never authenticated");
            Some(Close::Now)
        }
        () = ticket.evicted() => Some(Close::Now),
        () = ticket.close_requested() => {
            tracing::debug!(%peer, "closing a connection whose trust was taken back");
            Some(Close::Gracefully)
        }
        () = write_stalled(&writes, &activity, config.write_stall_timeout) => {
            tracing::debug!(%peer, "closing a connection whose peer stopped reading");
            Some(Close::Now)
        }
    };
    if let Some(Close::Gracefully) = close {
        let _ = finish.send(());
        tokio::select! {
            result = connection.as_mut() => {
                if let Err(e) = result {
                    tracing::debug!(%peer, error = %e, "connection ended with an error");
                }
            }
            () = tokio::time::sleep(config.drain_timeout) => {
                tracing::debug!(%peer, "connection didn't close within the drain timeout");
            }
            () = ticket.evicted() => {}
            () = write_stalled(&writes, &activity, config.write_stall_timeout) => {}
        }
    }
    drop(connection);
    // A connection upgraded to a WebSocket lives on in its handler's task.
    // It keeps its slot until it closes; its handler watches for a dead peer
    // and hears of a stop from `HostStopping`. Any other is closed by now.
    tokio::select! {
        _ = &mut closed => return,
        () = stopping(&mut stopped) => {}
    }
    let _ = tokio::time::timeout(config.drain_timeout, closed).await;
}

type HttpResult = Result<(), Box<dyn Error + Send + Sync>>;

/// Runs an HTTP connection, asking it to close with `graceful` once
/// `finishing` is sent.
async fn run_http<C, E>(
    connection: C,
    finishing: oneshot::Receiver<()>,
    graceful: impl FnOnce(Pin<&mut C>),
) -> HttpResult
where
    C: Future<Output = Result<(), E>>,
    E: Into<Box<dyn Error + Send + Sync>>,
{
    let mut connection = std::pin::pin!(connection);
    tokio::select! {
        result = connection.as_mut() => return result.map_err(Into::into),
        Ok(()) = finishing => {}
    }
    graceful(connection.as_mut());
    connection.await.map_err(Into::into)
}

/// Tells a handler whose work outlives its request, such as a WebSocket,
/// that the host is stopping. In every request's extensions under
/// [`serve_tls`].
#[derive(Clone)]
pub(crate) struct HostStopping(watch::Receiver<bool>);

impl HostStopping {
    /// Completes once the host starts to stop.
    pub async fn wait(mut self) {
        stopping(&mut self.0).await;
    }
}

/// Completes once shutdown starts (or the server is gone).
async fn stopping(stopped: &mut watch::Receiver<bool>) {
    let _ = stopped.wait_for(|stop| *stop).await;
}

/// Completes at `deadline` if the connection still isn't trusted by then.
async fn still_untrusted(trust: &ConnectionTrust, deadline: Instant) {
    tokio::time::sleep_until(deadline).await;
    if trust.is_trusted() {
        std::future::pending::<()>().await;
    }
}

/// Completes once no request has been in flight for `timeout`. Any change
/// to the count restarts the clock, so a request that starts and finishes
/// between two looks still counts as activity.
async fn idle(requests: &mut watch::Receiver<usize>, timeout: Duration) {
    loop {
        let busy = *requests.borrow_and_update() > 0;
        let changed = if busy {
            Ok(requests.changed().await)
        } else {
            tokio::time::timeout(timeout, requests.changed()).await
        };
        match changed {
            Ok(Ok(())) => continue,
            Ok(Err(_)) => return std::future::pending().await,
            Err(_) => return,
        }
    }
}

/// Completes once the peer has kept the host waiting for `timeout`: a
/// response body has handed over a chunk and not been asked for the next,
/// or the socket has refused writes with no byte getting through.
///
/// Progress is counted per response, not in socket bytes, so the host's own
/// HTTP/2 pings (which a peer can let through while it never opens a
/// stream's window) don't reset the clock. Pings can't pass a socket that
/// refuses writes, so counting bytes there is safe.
async fn write_stalled(writes: &WriteProgress, activity: &Activity, timeout: Duration) {
    let tick = (timeout / 4).clamp(Duration::from_millis(10), Duration::from_secs(1));
    let mut ticks = tokio::time::interval(tick);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut seen = writes.written.load(Ordering::Relaxed);
    let mut blocked_since = None;
    loop {
        ticks.tick().await;
        if activity
            .longest_wait()
            .is_some_and(|waited| waited >= timeout)
        {
            return;
        }
        let written = writes.written.load(Ordering::Relaxed);
        if !writes.blocked.load(Ordering::Relaxed) || written != seen {
            seen = written;
            blocked_since = None;
            continue;
        }
        if blocked_since.get_or_insert_with(Instant::now).elapsed() >= timeout {
            return;
        }
    }
}

/// What a connection is doing, for the idle and write-stall checks.
struct Activity {
    /// Requests from arrival until their response body is done or dropped.
    in_flight: watch::Sender<usize>,
    /// Response bodies still being written, by id: since when each has been
    /// waiting for the connection to ask for its next chunk, or `None`
    /// while it is producing one.
    bodies: Mutex<HashMap<u64, Option<Instant>>>,
    next_body: AtomicU64,
}

impl Activity {
    fn new() -> Self {
        Activity {
            in_flight: watch::channel(0).0,
            bodies: Mutex::new(HashMap::new()),
            next_body: AtomicU64::new(0),
        }
    }

    fn bodies(&self) -> MutexGuard<'_, HashMap<u64, Option<Instant>>> {
        self.bodies.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How long the body that has waited longest has been waiting.
    fn longest_wait(&self) -> Option<Duration> {
        self.bodies()
            .values()
            .flatten()
            .min()
            .map(|since| since.elapsed())
    }
}

/// `router` with each request counted in `activity`, and the connection's
/// `trust` and `stopping` in its extensions.
fn tracked(
    router: Router,
    activity: Arc<Activity>,
    trust: ConnectionTrust,
    stopping: HostStopping,
) -> impl tower::Service<
    Request<hyper::body::Incoming>,
    Response = Response,
    Error = Infallible,
    Future = impl Future<Output = Result<Response, Infallible>> + Send,
> + Clone {
    tower::service_fn(move |mut request: Request<hyper::body::Incoming>| {
        let in_flight = InFlight::start(activity.clone());
        request.extensions_mut().insert(trust.clone());
        request.extensions_mut().insert(stopping.clone());
        let response = router.clone().oneshot(request);
        async move {
            let response = response.await?;
            Ok(response.map(|inner| Body::new(TrackedBody::new(inner, in_flight))))
        }
    })
}

/// One request in flight; dropping it ends the count.
struct InFlight(Arc<Activity>);

impl InFlight {
    fn start(activity: Arc<Activity>) -> Self {
        activity.in_flight.send_modify(|n| *n += 1);
        InFlight(activity)
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.send_modify(|n| *n -= 1);
    }
}

/// A response body that keeps its request counted until it's dropped, and
/// records when it is waiting on the connection to take its next chunk.
struct TrackedBody {
    inner: Body,
    in_flight: InFlight,
    id: u64,
}

impl TrackedBody {
    /// The response head is on its way, so the body starts out waiting.
    fn new(inner: Body, in_flight: InFlight) -> Self {
        let activity = &in_flight.0;
        let id = activity.next_body.fetch_add(1, Ordering::Relaxed);
        activity.bodies().insert(id, Some(Instant::now()));
        TrackedBody {
            inner,
            in_flight,
            id,
        }
    }
}

impl Drop for TrackedBody {
    fn drop(&mut self) {
        self.in_flight.0.bodies().remove(&self.id);
    }
}

impl http_body::Body for TrackedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let result = Pin::new(&mut self.inner).poll_frame(cx);
        // Handed over a chunk: waiting until asked again. Otherwise the
        // body is producing (or done), which is no fault of the peer.
        let waiting = matches!(result, Poll::Ready(Some(Ok(_)))).then(Instant::now);
        self.in_flight.0.bodies().insert(self.id, waiting);
        result
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// Bytes that reached the socket, and whether the socket last refused a
/// write.
#[derive(Default)]
struct WriteProgress {
    written: AtomicU64,
    blocked: AtomicBool,
}

impl WriteProgress {
    fn record(&self, result: &Poll<io::Result<usize>>) {
        match result {
            Poll::Pending => self.blocked.store(true, Ordering::Relaxed),
            Poll::Ready(Ok(n)) if *n > 0 => {
                self.written.fetch_add(*n as u64, Ordering::Relaxed);
                self.blocked.store(false, Ordering::Relaxed);
            }
            Poll::Ready(_) => {}
        }
    }
}

/// The raw connection, with its writes recorded in [`WriteProgress`].
struct WatchedIo<IO> {
    inner: IO,
    progress: Arc<WriteProgress>,
    /// Never sent on: its receiver hears when the connection is dropped.
    _open: oneshot::Sender<Infallible>,
}

impl<IO: AsyncRead + Unpin> AsyncRead for WatchedIo<IO> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<IO: AsyncWrite + Unpin> AsyncWrite for WatchedIo<IO> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(cx, buf);
        self.progress.record(&result);
        result
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write_vectored(cx, bufs);
        self.progress.record(&result);
        result
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_flush(cx);
        self.progress
            .blocked
            .store(result.is_pending(), Ordering::Relaxed);
        result
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Serves `router` on one stream that is already connected, HTTP/1.1 or
/// HTTP/2, until the peer closes it. For transports where the host dials out
/// rather than listens, such as a USB link to a device. The stream is used
/// as it is: whatever secures it is the caller's. Requests carry no
/// [`ConnectionTrust`], and none of [`ServeConfig`]'s limits apply.
pub async fn serve_connection<IO>(
    io: IO,
    router: Router,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    auto::Builder::new(TokioExecutor::new())
        .serve_connection_with_upgrades(TokioIo::new(io), TowerToHyperService::new(router))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_valid() {
        ServeConfig::default().validate().unwrap();
    }

    #[test]
    fn out_of_range_limits_are_rejected() {
        let base = ServeConfig::default();
        for (config, field) in [
            (
                ServeConfig {
                    max_connections: 0,
                    ..base.clone()
                },
                "max_connections",
            ),
            (
                ServeConfig {
                    max_connections: usize::MAX,
                    ..base.clone()
                },
                "max_connections",
            ),
            (
                ServeConfig {
                    max_untrusted_connections: 0,
                    ..base.clone()
                },
                "max_untrusted_connections",
            ),
            (
                ServeConfig {
                    max_untrusted_per_peer: 0,
                    ..base.clone()
                },
                "max_untrusted_per_peer",
            ),
            (
                ServeConfig {
                    http2_max_concurrent_streams: 0,
                    ..base.clone()
                },
                "http2_max_concurrent_streams",
            ),
            (
                ServeConfig {
                    idle_timeout: Duration::ZERO,
                    ..base.clone()
                },
                "idle_timeout",
            ),
            (
                ServeConfig {
                    header_read_timeout: Duration::MAX,
                    ..base.clone()
                },
                "header_read_timeout",
            ),
        ] {
            let err = config.validate().unwrap_err();
            assert!(err.to_string().contains(field), "{err}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_between_two_looks_still_resets_idle() {
        let activity = Arc::new(Activity::new());
        let mut requests = activity.in_flight.subscribe();
        let timeout = Duration::from_millis(300);
        let idle = tokio::spawn(async move { idle(&mut requests, timeout).await });
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            // Starts and ends without the idle task running in between.
            drop(InFlight::start(activity.clone()));
        }
        assert!(!idle.is_finished());
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert!(idle.is_finished());
    }
}
