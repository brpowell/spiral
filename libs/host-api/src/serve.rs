//! Running the router over TLS on a listener, or on a single stream.

use axum::serve::Listener;
use axum::Router;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::service::TowerToHyperService;
use std::error::Error;
use std::fmt::Debug;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;

/// Connection-level limits for [`serve_tls`]. Per-request limits live in the
/// router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeConfig {
    /// Open connections, handshaking ones included. A connection that
    /// arrives over the cap is closed at once rather than queued, so a flood
    /// fails fast instead of piling up behind slots that may never free.
    pub max_connections: usize,
    /// How long a peer gets to finish the TLS handshake.
    pub handshake_timeout: Duration,
    /// HTTP/1: how long a peer gets to send a request's headers. The clock
    /// also runs while a keep-alive connection waits for its next request,
    /// so it is the HTTP/1 idle timeout too.
    pub header_read_timeout: Duration,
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
            handshake_timeout: Duration::from_secs(10),
            header_read_timeout: Duration::from_secs(15),
            http2_max_concurrent_streams: 32,
            http2_keep_alive_interval: Duration::from_secs(30),
            drain_timeout: Duration::from_secs(10),
        }
    }
}

/// Serves `router` over TLS on every connection `listener` accepts, until
/// `shutdown` completes.
///
/// The host opens the listener; this crate never binds an address. Each
/// connection runs in its own task, so a slow handshake never holds up the
/// next accept. HTTP/2 or HTTP/1.1 is picked by ALPN: HTTP/1.1 unless the
/// client asked for `h2`.
///
/// On shutdown it stops accepting, drops connections still handshaking,
/// asks the rest to close after their in-flight requests (HTTP/1 stops
/// keep-alive, HTTP/2 sends GOAWAY), and after
/// [`drain_timeout`](ServeConfig::drain_timeout) closes whatever is left.
///
/// The peer address is only logged. The router never sees it, so no request
/// is trusted for where it comes from.
pub async fn serve_tls<L>(
    mut listener: L,
    tls: Arc<rustls::ServerConfig>,
    router: Router,
    config: ServeConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) where
    L: Listener,
    L::Addr: Debug,
{
    let acceptor = TlsAcceptor::from(tls);
    let config = Arc::new(config);
    let slots = Arc::new(Semaphore::new(config.max_connections));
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
                    slot,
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
/// closes or shutdown asks it to finish. `_slot` frees the connection's
/// place under the cap when the task ends, however it ends.
async fn serve_tls_connection<IO>(
    io: IO,
    peer: String,
    acceptor: TlsAcceptor,
    router: Router,
    config: Arc<ServeConfig>,
    mut stopped: watch::Receiver<bool>,
    _slot: OwnedSemaphorePermit,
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
    let connection = builder.serve_connection(TokioIo::new(tls), TowerToHyperService::new(router));
    tokio::pin!(connection);

    let result = tokio::select! {
        result = connection.as_mut() => result,
        () = stopping(&mut stopped) => {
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
