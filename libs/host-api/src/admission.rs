//! Which connections [`serve_tls`](crate::serve_tls) keeps open.
//!
//! A connection starts untrusted. It becomes trusted when a request on it
//! authenticates (or when pairing vouches for it, see [`ConnectionTrust`]).
//! Untrusted connections have their own small pool. When a newcomer needs
//! room, an older untrusted connection is evicted rather than the newcomer
//! refused, so a peer without a token can churn connections but never hold
//! slots against a paired device. Connections still in their TLS handshake
//! go first, then the oldest: a flood of bare TCP connects pushes out only
//! other handshakes, and an attacker has to finish real handshakes to push
//! out a client that is about to authenticate. Trusted connections are
//! never evicted; when every slot is trusted, newcomers are refused. One
//! device may hold only so many trusted connections, so a single token (a
//! leaked one, or a buggy client) can't take every slot from the others.
//!
//! This makes a denial of service from the LAN harder, not impossible: a
//! peer that completes handshakes fast enough can still keep a new client
//! from authenticating. It can't touch connections that already have.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::Notify;

/// Connection limits, copied from [`ServeConfig`](crate::ServeConfig).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub total: usize,
    pub untrusted: usize,
    pub untrusted_per_peer: usize,
    /// Trusted connections one device may hold.
    pub trusted_per_device: usize,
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
    /// The untrusted connections still in their TLS handshake.
    handshaking: BTreeSet<u64>,
    untrusted_by_peer: HashMap<IpAddr, BTreeSet<u64>>,
    /// Trusted connections by the device whose token trusted them.
    trusted_by_device: HashMap<Arc<str>, BTreeSet<u64>>,
}

struct Open {
    peer: Option<IpAddr>,
    trusted: bool,
    /// The device a token trusted it as. A connection is counted under the
    /// first device that authenticates on it.
    device: Option<Arc<str>>,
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
                handshaking: BTreeSet::new(),
                untrusted_by_peer: HashMap::new(),
                trusted_by_device: HashMap::new(),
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
            let victim = state
                .untrusted_by_peer
                .get(&peer)
                .filter(|ids| ids.len() >= limits.untrusted_per_peer)
                .and_then(|ids| state.victim(ids));
            if let Some(id) = victim {
                state.evict(id, "the peer's untrusted limit");
            }
        }
        if state.untrusted.len() >= limits.untrusted {
            if let Some(id) = state.victim(&state.untrusted) {
                state.evict(id, "the untrusted limit");
            }
        }
        if state.open.len() >= limits.total {
            match state.victim(&state.untrusted) {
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
                device: None,
                evict: evict.clone(),
            },
        );
        state.untrusted.insert(id);
        state.handshaking.insert(id);
        if let Some(peer) = peer {
            state.untrusted_by_peer.entry(peer).or_default().insert(id);
        }
        Ok(Ticket {
            trust: ConnectionTrust {
                inner: Arc::new(TrustInner {
                    trusted: AtomicBool::new(false),
                    counted: AtomicBool::new(false),
                    state: self.state.clone(),
                    id,
                    close: Notify::new(),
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
    /// Which of the untrusted connections `ids` to evict first: the oldest
    /// still in its handshake, or else the oldest.
    fn victim(&self, ids: &BTreeSet<u64>) -> Option<u64> {
        ids.iter()
            .find(|id| self.handshaking.contains(id))
            .or_else(|| ids.first())
            .copied()
    }

    /// Takes `id` out of the untrusted pool, still open.
    fn forget_untrusted(&mut self, id: u64, peer: Option<IpAddr>) {
        self.untrusted.remove(&id);
        self.handshaking.remove(&id);
        if let Some(peer) = peer {
            if let Some(ids) = self.untrusted_by_peer.get_mut(&peer) {
                ids.remove(&id);
                if ids.is_empty() {
                    self.untrusted_by_peer.remove(&peer);
                }
            }
        }
    }

    /// Takes `id` out of its device's count.
    fn forget_device(&mut self, id: u64, device: Option<&Arc<str>>) {
        if let Some(device) = device {
            if let Some(ids) = self.trusted_by_device.get_mut(device) {
                ids.remove(&id);
                if ids.is_empty() {
                    self.trusted_by_device.remove(device);
                }
            }
        }
    }

    /// Takes a connection that is closing out of every count.
    fn forget(&mut self, id: u64, open: &Open) {
        self.forget_untrusted(id, open.peer);
        self.forget_device(id, open.device.as_ref());
    }

    /// Closes `id`: it stops counting at once, and its task is told to
    /// drop the connection.
    fn evict(&mut self, id: u64, reason: &str) {
        if let Some(open) = self.open.remove(&id) {
            self.forget(id, &open);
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

    /// Completes once something on the connection asked for it to close
    /// (see [`ConnectionTrust::close_after_response`]).
    pub async fn close_requested(&self) {
        self.trust.inner.close.notified().await;
    }

    /// Records that the connection finished its TLS handshake, so it is
    /// evicted after connections still handshaking.
    pub fn handshaken(&self) {
        let inner = &self.trust.inner;
        lock(&inner.state).handshaking.remove(&inner.id);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let inner = &self.trust.inner;
        let mut state = lock(&inner.state);
        if let Some(open) = state.open.remove(&inner.id) {
            state.forget(inner.id, &open);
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
    /// Counted under a device already (see
    /// [`ConnectionTrust::mark_trusted_as`]).
    counted: AtomicBool,
    state: Arc<Mutex<State>>,
    id: u64,
    /// Asks the connection's task to close it gracefully.
    close: Notify,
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

    /// Marks the connection trusted on the strength of `device`'s token,
    /// counting it under that device. `false`, changing nothing, when the
    /// device already holds its
    /// [`max_trusted_per_device`](crate::ServeConfig::max_trusted_per_device)
    /// other trusted connections: refuse the request then, and close this
    /// connection. Other devices are unaffected. A connection is counted under the first
    /// device that authenticates on it.
    pub(crate) fn mark_trusted_as(&self, device: &str) -> bool {
        if self.inner.counted.load(Ordering::Acquire) {
            return true;
        }
        let mut state = lock(&self.inner.state);
        let limit = state.limits.trusted_per_device;
        let id = self.inner.id;
        let Some(open) = state.open.get(&id) else {
            // Closing already: nothing to count.
            return true;
        };
        if open.device.is_none() {
            let held = state.trusted_by_device.get(device).map_or(0, BTreeSet::len);
            if held >= limit {
                tracing::warn!(
                    device,
                    held,
                    "a device is over its trusted connection limit; refusing another"
                );
                return false;
            }
            let device: Arc<str> = device.into();
            state
                .trusted_by_device
                .entry(Arc::clone(&device))
                .or_default()
                .insert(id);
            let open = state.open.get_mut(&id).expect("looked up above");
            open.device = Some(device);
        }
        let open = state.open.get_mut(&id).expect("looked up above");
        open.trusted = true;
        let peer = open.peer;
        state.forget_untrusted(id, peer);
        self.inner.trusted.store(true, Ordering::Release);
        self.inner.counted.store(true, Ordering::Release);
        true
    }

    pub fn is_trusted(&self) -> bool {
        self.inner.trusted.load(Ordering::Acquire)
    }

    /// Takes the connection's trust back and closes it once the responses
    /// in flight have gone out: on HTTP/1 after the current response, on
    /// HTTP/2 after a GOAWAY lets open streams finish. It stops counting
    /// against any limit at once, as an evicted connection does.
    ///
    /// For a route that marked its connection trusted on a credential that
    /// then led nowhere, such as a pairing the user declined: the connection
    /// has no token, so it must not keep a slot no newcomer can take.
    pub(crate) fn close_after_response(&self) {
        self.inner.trusted.store(false, Ordering::Release);
        let mut state = lock(&self.inner.state);
        if let Some(open) = state.open.remove(&self.inner.id) {
            state.forget(self.inner.id, &open);
        }
        drop(state);
        self.inner.close.notify_one();
    }
}

impl fmt::Debug for ConnectionTrust {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionTrust")
            .field("trusted", &self.is_trusted())
            .finish()
    }
}

/// The address a peer is counted under: its full address, with
/// IPv4-mapped IPv6 addresses counted as IPv4. Not the IPv6 /64: on a home
/// network every device shares one /64 (and every link-local address shares
/// fe80::/64), so a /64 bucket would put an attacker and a paired phone
/// together. A peer that rotates addresses is held back by the untrusted
/// pool instead.
fn peer_key(ip: IpAddr) -> IpAddr {
    ip.to_canonical()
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
            trusted_per_device: total,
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

    fn close_was_requested(ticket: &Ticket) -> bool {
        let mut cx = Context::from_waker(Waker::noop());
        let requested = std::pin::pin!(ticket.close_requested());
        matches!(requested.poll(&mut cx), Poll::Ready(()))
    }

    #[test]
    fn closing_takes_trust_back_and_frees_the_slot() {
        let admission = admission(1, 1, 1);
        let ticket = admission.admit(ip("10.0.0.1")).unwrap();
        ticket.trust().mark_trusted();
        assert_eq!(admission.counts(), (1, 0));
        // Every slot is trusted: a newcomer is refused.
        assert_eq!(
            admission.admit(ip("10.0.0.2")).err(),
            Some(Refused::AllTrusted)
        );
        assert!(!close_was_requested(&ticket));

        ticket.trust().close_after_response();
        assert!(!ticket.trust().is_trusted());
        assert_eq!(admission.counts(), (0, 0));
        assert!(close_was_requested(&ticket));
        assert!(!was_evicted(&ticket), "a graceful close, not an eviction");
        // The slot is free for the next connection.
        let next = admission.admit(ip("10.0.0.2")).unwrap();
        assert_eq!(admission.counts(), (1, 1));
        drop(ticket);
        assert_eq!(
            admission.counts(),
            (1, 1),
            "the old ticket frees nothing twice"
        );
        drop(next);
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
        // A phone and an attacker on the same home /64.
        let phone = admission.admit(ip("fd00::1")).unwrap();
        let first = admission.admit(ip("fd00::bad")).unwrap();
        let _second = admission.admit(ip("fd00::bad")).unwrap();
        let _third = admission.admit(ip("fd00::bad")).unwrap();
        assert!(was_evicted(&first));
        assert!(!was_evicted(&phone));
        // Link-local addresses all share fe80::/64 too.
        let laptop = admission.admit(ip("fe80::1")).unwrap();
        for _ in 0..3 {
            admission.admit(ip("fe80::bad")).unwrap();
        }
        assert!(!was_evicted(&laptop));
    }

    #[test]
    fn connections_still_handshaking_are_evicted_first() {
        let admission = admission(10, 3, 10);
        let client = admission.admit(ip("10.0.0.1")).unwrap();
        client.handshaken();
        let mut flood = Vec::new();
        for n in 0..10 {
            flood.push(admission.admit(ip(&format!("10.0.1.{n}"))).unwrap());
        }
        assert!(!was_evicted(&client));
        // Only once every untrusted connection has finished its handshake
        // does the oldest go.
        for ticket in flood.iter().rev().take(2) {
            ticket.handshaken();
        }
        admission.admit(ip("10.0.2.1")).unwrap();
        assert!(was_evicted(&client));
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

    /// L1: one device's token can hold only so many trusted connections.
    /// Past that its next connection is refused, and other devices still get
    /// in.
    #[test]
    fn a_device_holds_at_most_its_share_of_trusted_connections() {
        let admission = Admission::new(Limits {
            total: 10,
            untrusted: 10,
            untrusted_per_peer: 10,
            trusted_per_device: 3,
        });
        let mut phone = Vec::new();
        for _ in 0..3 {
            let ticket = admission.admit(ip("10.0.0.1")).unwrap();
            assert!(ticket.trust().mark_trusted_as("phone"));
            phone.push(ticket);
        }
        let fourth = admission.admit(ip("10.0.0.1")).unwrap();
        assert!(!fourth.trust().mark_trusted_as("phone"));
        assert!(!fourth.trust().is_trusted());
        assert_eq!(admission.counts(), (4, 1));
        // Its connections already trusted carry on, as often as they ask.
        assert!(phone[0].trust().mark_trusted_as("phone"));
        // Another device is unaffected.
        let tablet = admission.admit(ip("10.0.0.2")).unwrap();
        assert!(tablet.trust().mark_trusted_as("tablet"));
        // A connection the phone closes makes room for another of its own.
        drop(phone.pop());
        assert!(fourth.trust().mark_trusted_as("phone"));
        // Taking trust back frees the device's share too.
        phone[0].trust().close_after_response();
        let fifth = admission.admit(ip("10.0.0.1")).unwrap();
        assert!(fifth.trust().mark_trusted_as("phone"));
        let sixth = admission.admit(ip("10.0.0.1")).unwrap();
        assert!(!sixth.trust().mark_trusted_as("phone"));
    }

    /// A connection counts under the first device that authenticates on it,
    /// once.
    #[test]
    fn a_connection_counts_once_under_its_first_device() {
        let admission = Admission::new(Limits {
            total: 10,
            untrusted: 10,
            untrusted_per_peer: 10,
            trusted_per_device: 1,
        });
        let shared = admission.admit(None).unwrap();
        assert!(shared.trust().mark_trusted_as("phone"));
        assert!(shared.trust().mark_trusted_as("tablet"));
        let tablet = admission.admit(None).unwrap();
        assert!(tablet.trust().mark_trusted_as("tablet"));
        // A connection trusted by pairing has no device until a token
        // authenticates on it.
        let paired = admission.admit(None).unwrap();
        paired.trust().mark_trusted();
        assert!(!paired.trust().mark_trusted_as("phone"));
        drop(shared);
        assert!(paired.trust().mark_trusted_as("phone"));
    }

    #[test]
    fn peers_are_counted_by_full_address() {
        assert_eq!(
            peer_key("::ffff:10.0.0.1".parse().unwrap()),
            ip("10.0.0.1").unwrap()
        );
        assert_eq!(
            peer_key("2001:db8:1:2:aaaa::1".parse().unwrap()),
            ip("2001:db8:1:2:aaaa::1").unwrap()
        );
    }
}
