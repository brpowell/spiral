//! Which connections [`serve_tls`](crate::serve_tls) keeps open.
//!
//! A connection starts untrusted. It becomes trusted when a request on it
//! authenticates (or when pairing vouches for it, see [`ConnectionTrust`]).
//! Untrusted connections have their own small pool. When a newcomer needs
//! room, the oldest untrusted connection is evicted rather than the
//! newcomer refused, so a peer without a token can churn connections but
//! never hold slots against a paired device. Trusted connections are never
//! evicted; when every slot is trusted, newcomers are refused.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::Notify;

/// Connection limits, copied from [`ServeConfig`](crate::ServeConfig).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub total: usize,
    pub untrusted: usize,
    pub untrusted_per_peer: usize,
}

/// The open connections and their pools.
#[derive(Clone)]
pub(crate) struct Admission {
    state: Arc<Mutex<State>>,
}

struct State {
    limits: Limits,
    next_id: u64,
    open: HashMap<u64, Open>,
    /// Untrusted connections, oldest first (ids only grow).
    untrusted: BTreeSet<u64>,
    untrusted_by_peer: HashMap<IpAddr, BTreeSet<u64>>,
}

struct Open {
    peer: Option<IpAddr>,
    trusted: bool,
    evict: Arc<Notify>,
}

/// Why a connection couldn't be admitted.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Every slot holds a trusted connection.
    AllTrusted,
}

impl Admission {
    pub fn new(limits: Limits) -> Self {
        Admission {
            state: Arc::new(Mutex::new(State {
                limits,
                next_id: 0,
                open: HashMap::new(),
                untrusted: BTreeSet::new(),
                untrusted_by_peer: HashMap::new(),
            })),
        }
    }

    /// Admits a new, untrusted connection from `peer`, evicting older
    /// untrusted connections to make room.
    pub fn admit(&self, peer: Option<IpAddr>) -> Result<Ticket, Refused> {
        let peer = peer.map(peer_key);
        let mut state = lock(&self.state);
        let limits = state.limits;
        if let Some(peer) = peer {
            let oldest = state
                .untrusted_by_peer
                .get(&peer)
                .filter(|ids| ids.len() >= limits.untrusted_per_peer)
                .and_then(|ids| ids.first().copied());
            if let Some(id) = oldest {
                state.evict(id, "the peer's untrusted limit");
            }
        }
        if state.untrusted.len() >= limits.untrusted {
            if let Some(id) = state.untrusted.first().copied() {
                state.evict(id, "the untrusted limit");
            }
        }
        if state.open.len() >= limits.total {
            match state.untrusted.first().copied() {
                Some(id) => state.evict(id, "the connection limit"),
                None => return Err(Refused::AllTrusted),
            }
        }

        let id = state.next_id;
        state.next_id += 1;
        let evict = Arc::new(Notify::new());
        state.open.insert(
            id,
            Open {
                peer,
                trusted: false,
                evict: evict.clone(),
            },
        );
        state.untrusted.insert(id);
        if let Some(peer) = peer {
            state.untrusted_by_peer.entry(peer).or_default().insert(id);
        }
        Ok(Ticket {
            trust: ConnectionTrust {
                inner: Arc::new(TrustInner {
                    trusted: AtomicBool::new(false),
                    state: self.state.clone(),
                    id,
                }),
            },
            evict,
        })
    }

    #[cfg(test)]
    fn counts(&self) -> (usize, usize) {
        let state = lock(&self.state);
        (state.open.len(), state.untrusted.len())
    }
}

impl State {
    /// Takes `id` out of the untrusted pool, still open.
    fn forget_untrusted(&mut self, id: u64, peer: Option<IpAddr>) {
        self.untrusted.remove(&id);
        if let Some(peer) = peer {
            if let Some(ids) = self.untrusted_by_peer.get_mut(&peer) {
                ids.remove(&id);
                if ids.is_empty() {
                    self.untrusted_by_peer.remove(&peer);
                }
            }
        }
    }

    /// Closes `id`: it stops counting at once, and its task is told to
    /// drop the connection.
    fn evict(&mut self, id: u64, reason: &str) {
        if let Some(open) = self.open.remove(&id) {
            self.forget_untrusted(id, open.peer);
            open.evict.notify_one();
            tracing::debug!(peer = ?open.peer, reason, "evicted an untrusted connection");
        }
    }
}

/// One admitted connection. Dropping it frees the connection's slot.
pub(crate) struct Ticket {
    trust: ConnectionTrust,
    evict: Arc<Notify>,
}

impl Ticket {
    /// Completes if the connection was evicted to make room.
    pub async fn evicted(&self) {
        self.evict.notified().await;
    }

    pub fn trust(&self) -> &ConnectionTrust {
        &self.trust
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let inner = &self.trust.inner;
        let mut state = lock(&inner.state);
        if let Some(open) = state.open.remove(&inner.id) {
            state.forget_untrusted(inner.id, open.peer);
        }
    }
}

/// Whether a connection is trusted: whether something on it has proven it
/// may use the API.
///
/// `serve_tls` puts one in every request's extensions. The auth layer marks
/// the connection trusted on the first request with a valid token. An
/// unauthenticated route that verifies a credential of its own, such as a
/// pairing endpoint checking the pairing secret, must call
/// [`mark_trusted`](Self::mark_trusted) once the check passes: until then
/// the connection is untrusted, can be evicted for a newcomer, and is closed
/// after [`untrusted_timeout`](crate::ServeConfig::untrusted_timeout).
///
/// Trust is per connection and never comes from the peer's address.
#[derive(Clone)]
pub struct ConnectionTrust {
    inner: Arc<TrustInner>,
}

struct TrustInner {
    trusted: AtomicBool,
    state: Arc<Mutex<State>>,
    id: u64,
}

impl ConnectionTrust {
    /// Marks the connection trusted: it leaves the untrusted pool and is
    /// never evicted or timed out for being untrusted.
    pub fn mark_trusted(&self) {
        if self.inner.trusted.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut state = lock(&self.inner.state);
        if let Some(open) = state.open.get_mut(&self.inner.id) {
            open.trusted = true;
            let peer = open.peer;
            state.forget_untrusted(self.inner.id, peer);
        }
    }

    pub fn is_trusted(&self) -> bool {
        self.inner.trusted.load(Ordering::Acquire)
    }
}

impl fmt::Debug for ConnectionTrust {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionTrust")
            .field("trusted", &self.is_trusted())
            .finish()
    }
}

/// The address a peer is counted under: an IPv4 address, or the /64 of an
/// IPv6 one, since a single IPv6 device can use any address in its /64.
/// IPv4-mapped IPv6 addresses count as IPv4.
fn peer_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6(Ipv6Addr::from(u128::from(v6) & !((1u128 << 64) - 1))),
        v4 => v4,
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    fn admission(total: usize, untrusted: usize, untrusted_per_peer: usize) -> Admission {
        Admission::new(Limits {
            total,
            untrusted,
            untrusted_per_peer,
        })
    }

    fn ip(s: &str) -> Option<IpAddr> {
        Some(s.parse().unwrap())
    }

    fn was_evicted(ticket: &Ticket) -> bool {
        let mut cx = Context::from_waker(Waker::noop());
        let evicted = std::pin::pin!(ticket.evicted());
        matches!(evicted.poll(&mut cx), Poll::Ready(()))
    }

    #[test]
    fn a_newcomer_evicts_the_oldest_untrusted_connection() {
        let admission = admission(10, 2, 10);
        let first = admission.admit(ip("10.0.0.1")).unwrap();
        let second = admission.admit(ip("10.0.0.2")).unwrap();
        let third = admission.admit(ip("10.0.0.3")).unwrap();
        assert!(was_evicted(&first));
        assert!(!was_evicted(&second));
        assert!(!was_evicted(&third));
        assert_eq!(admission.counts(), (2, 2));
    }

    #[test]
    fn a_peer_over_its_limit_evicts_only_its_own_connections() {
        let admission = admission(10, 10, 2);
        let other = admission.admit(ip("10.0.0.9")).unwrap();
        let first = admission.admit(ip("fd00::1")).unwrap();
        let _second = admission.admit(ip("fd00::2")).unwrap();
        // Same /64, so the same peer.
        let _third = admission.admit(ip("fd00::ffff:1")).unwrap();
        assert!(was_evicted(&first));
        assert!(!was_evicted(&other));
        // Another /64 is another peer.
        admission.admit(ip("fd00:0:0:1::1")).unwrap();
        assert!(!was_evicted(&other));
    }

    #[test]
    fn trusted_connections_are_never_evicted() {
        let admission = admission(2, 2, 2);
        let trusted = admission.admit(ip("10.0.0.1")).unwrap();
        trusted.trust().mark_trusted();
        let untrusted = admission.admit(ip("10.0.0.2")).unwrap();
        let _newcomer = admission.admit(ip("10.0.0.3")).unwrap();
        assert!(was_evicted(&untrusted));
        assert!(!was_evicted(&trusted));

        _newcomer.trust().mark_trusted();
        assert_eq!(
            admission.admit(ip("10.0.0.4")).err(),
            Some(Refused::AllTrusted)
        );
        drop(trusted);
        admission.admit(ip("10.0.0.4")).unwrap();
    }

    #[test]
    fn dropping_a_ticket_frees_its_slots() {
        let admission = admission(2, 2, 1);
        let first = admission.admit(ip("10.0.0.1")).unwrap();
        assert_eq!(admission.counts(), (1, 1));
        drop(first);
        assert_eq!(admission.counts(), (0, 0));
        let again = admission.admit(ip("10.0.0.1")).unwrap();
        again.trust().mark_trusted();
        assert_eq!(admission.counts(), (1, 0));
        // An evicted ticket dropped later doesn't free someone else's slot.
        let a = admission.admit(None).unwrap();
        let _b = admission.admit(None).unwrap();
        assert!(was_evicted(&a));
        drop(a);
        assert_eq!(admission.counts(), (2, 1));
    }

    #[test]
    fn peers_are_counted_by_ipv4_address_or_ipv6_64() {
        assert_eq!(
            peer_key("::ffff:10.0.0.1".parse().unwrap()),
            ip("10.0.0.1").unwrap()
        );
        assert_eq!(
            peer_key("2001:db8:1:2:aaaa::1".parse().unwrap()),
            ip("2001:db8:1:2::").unwrap()
        );
        assert_ne!(
            peer_key("10.0.0.1".parse().unwrap()),
            ip("10.0.0.2").unwrap()
        );
    }
}
