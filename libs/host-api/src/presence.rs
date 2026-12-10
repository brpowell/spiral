//! Which paired devices are connected right now.
//!
//! [`DevicePresence`] keeps the set of connected device ids and publishes it
//! on every change. It knows nothing of HTTP: sources tell it a device was
//! active ([`touch`](DevicePresence::touch)), is active for as long as a
//! guard lives ([`hold`](DevicePresence::hold)), or is gone
//! ([`gone`](DevicePresence::gone), [`clear`](DevicePresence::clear)).
//!
//! There are two sources. The main one is the live channel
//! (`/v1/devices/self/live`): one hold for as long as the socket is open,
//! and [`leave`](PresenceHold::leave) when it ends, so the device goes then.
//! The other is request activity, for a device without a channel: the
//! [`DeviceStore`](crate::DeviceStore) touches a device whenever its token
//! authenticates and marks it gone when it is revoked, and the router holds
//! it for the life of each authenticated request, streamed body included. A
//! device is connected while anything holds it, and for [`IDLE_WINDOW`]
//! after its last request unless it has left since.

use crate::auth::AuthedDevice;
use crate::limits;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;
use tokio::sync::{watch, Notify};
use tokio::time::Instant;

/// How long a device counts as connected after its last activity ends.
///
/// A device that is using the app holds a live channel open, so this only
/// covers the moments without one: between the requests of a device that is
/// still connecting it, or that can't (a background download). It is no
/// longer than a vanished device's channel takes to be noticed.
pub const IDLE_WINDOW: Duration = Duration::from_secs(20);

/// The paired devices connected right now. Cheap to clone: clones share
/// one set.
///
/// Expiry runs on a task spawned on the current tokio runtime the first
/// time a device is added. Outside a runtime, idle devices stay until the
/// next change made inside one.
#[derive(Clone)]
pub struct DevicePresence {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for DevicePresence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DevicePresence")
            .field("idle", &self.inner.idle)
            .field("connected", &*self.inner.published.borrow())
            .finish()
    }
}

struct Inner {
    idle: Duration,
    state: Mutex<Tracked>,
    /// The connected ids, sent on every change.
    published: watch::Sender<BTreeSet<String>>,
    /// Wakes the expiry task when a deadline may have moved earlier.
    wake: Notify,
}

#[derive(Default)]
struct Tracked {
    devices: HashMap<String, Entry>,
    /// Numbers entries, so a hold outliving its entry (the device was
    /// revoked, the host stopped) never touches a later one.
    next_serial: u64,
    /// Whether the expiry task is running.
    sweeping: bool,
}

struct Entry {
    serial: u64,
    /// Holds alive. The device never expires while there are any.
    holds: usize,
    /// When its last activity ended, or started for a touch.
    last_active: Instant,
    /// The device left and hasn't been active since: it goes with its last
    /// hold, without an idle window.
    left: bool,
}

impl Default for DevicePresence {
    fn default() -> Self {
        DevicePresence::new(IDLE_WINDOW)
    }
}

impl DevicePresence {
    /// A tracker whose devices stay connected for `idle` after their last
    /// activity. [`Default`] uses [`IDLE_WINDOW`].
    pub fn new(idle: Duration) -> Self {
        DevicePresence {
            inner: Arc::new(Inner {
                idle,
                state: Mutex::new(Tracked::default()),
                published: watch::Sender::new(BTreeSet::new()),
                wake: Notify::new(),
            }),
        }
    }

    /// How long a device stays connected after its last activity.
    pub fn idle_window(&self) -> Duration {
        self.inner.idle
    }

    /// The connected device ids now.
    pub fn connected(&self) -> BTreeSet<String> {
        self.inner.published.borrow().clone()
    }

    /// The connected device ids, sent again whenever the set changes.
    pub fn subscribe(&self) -> watch::Receiver<BTreeSet<String>> {
        self.inner.published.subscribe()
    }

    /// The device was active just now: it is connected for the idle window
    /// from now, or longer if something holds it.
    pub fn touch(&self, device_id: &str) {
        let mut state = self.inner.state();
        let now = Instant::now();
        match state.devices.get_mut(device_id) {
            Some(entry) => {
                entry.last_active = entry.last_active.max(now);
                entry.left = false;
            }
            None => {
                let serial = state.next_serial;
                state.next_serial += 1;
                state.devices.insert(
                    device_id.to_string(),
                    Entry {
                        serial,
                        holds: 0,
                        last_active: now,
                        left: false,
                    },
                );
                self.inner.publish(&state);
            }
        }
        self.ensure_sweeping(&mut state);
    }

    /// Keeps a connected device connected until the hold is dropped, and for
    /// the idle window after. Call it after [`touch`](Self::touch): a device
    /// that isn't connected (never touched, expired, or marked gone in
    /// between) gets an empty hold, so a revoke racing a request can't bring
    /// the device back.
    pub fn hold(&self, device_id: &str) -> PresenceHold {
        let mut state = self.inner.state();
        let held = state.devices.get_mut(device_id).map(|entry| {
            entry.holds += 1;
            (device_id.to_string(), entry.serial)
        });
        PresenceHold {
            inner: held.map(|(device_id, serial)| HoldInner {
                presence: Arc::downgrade(&self.inner),
                device_id,
                serial,
            }),
        }
    }

    /// The device is gone, such as revoked: it drops out at once, whatever
    /// holds it. Its holds release nothing when they drop.
    pub fn gone(&self, device_id: &str) {
        let mut state = self.inner.state();
        if state.devices.remove(device_id).is_some() {
            self.inner.publish(&state);
        }
    }

    /// Every device is gone, such as when the host stops.
    pub fn clear(&self) {
        let mut state = self.inner.state();
        if !state.devices.is_empty() {
            state.devices.clear();
            self.inner.publish(&state);
        }
    }

    fn ensure_sweeping(&self, state: &mut Tracked) {
        if state.sweeping {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        state.sweeping = true;
        runtime.spawn(sweep(Arc::downgrade(&self.inner)));
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, Tracked> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sends the set if it changed. Called with the state locked, so sends
    /// go out in the order the changes were made.
    fn publish(&self, state: &Tracked) {
        let ids: BTreeSet<String> = state.devices.keys().cloned().collect();
        self.published.send_if_modified(|current| {
            if *current == ids {
                false
            } else {
                *current = ids;
                true
            }
        });
    }

    /// Drops the devices idle past the window and returns the next time
    /// one might expire, or `None` if none can until something changes.
    fn expire(&self, state: &mut Tracked, now: Instant) -> Option<Instant> {
        let before = state.devices.len();
        state
            .devices
            .retain(|_, entry| entry.holds > 0 || entry.last_active + self.idle > now);
        if state.devices.len() != before {
            self.publish(state);
        }
        state
            .devices
            .values()
            .filter(|entry| entry.holds == 0)
            .map(|entry| entry.last_active + self.idle)
            .min()
    }
}

/// Expires idle devices until there are none left, then stops; the next
/// touch starts it again. Ends early if the tracker is dropped.
async fn sweep(presence: Weak<Inner>) {
    loop {
        let Some(inner) = presence.upgrade() else {
            return;
        };
        let next = {
            let mut state = inner.state();
            let next = inner.expire(&mut state, Instant::now());
            if state.devices.is_empty() {
                state.sweeping = false;
                return;
            }
            next
        };
        // A wake sent since the state was unlocked isn't missed:
        // `notify_one` leaves a permit for the next wait.
        match next {
            Some(at) => tokio::select! {
                () = tokio::time::sleep_until(at) => {}
                () = inner.wake.notified() => {}
            },
            None => inner.wake.notified().await,
        }
    }
}

/// Keeps a device connected while it lives (see [`DevicePresence::hold`]).
/// Dropping it starts the device's idle window, unless the device
/// [left](Self::leave).
#[must_use = "the device counts as active only while the hold lives"]
#[derive(Debug)]
pub struct PresenceHold {
    inner: Option<HoldInner>,
}

#[derive(Debug)]
struct HoldInner {
    presence: Weak<Inner>,
    device_id: String,
    serial: u64,
}

impl PresenceHold {
    /// Whether this hold keeps a device connected. `false` for a device that
    /// wasn't connected when it was taken.
    pub fn is_holding(&self) -> bool {
        self.inner.is_some()
    }

    /// Whether this hold still keeps its device connected: `false` once the
    /// device is gone (revoked, the host stopped), even if it has come back
    /// since.
    pub fn still_holding(&self) -> bool {
        let Some(hold) = &self.inner else {
            return false;
        };
        let Some(inner) = hold.presence.upgrade() else {
            return false;
        };
        let state = inner.state();
        state
            .devices
            .get(&hold.device_id)
            .is_some_and(|entry| entry.serial == hold.serial)
    }

    /// Drops the hold because the device left, last heard from at `heard`
    /// (now, if it said goodbye). It drops out with its last hold, at once
    /// if this is it, without an idle window. Other holds, such as a
    /// response still streaming, keep it until they end. If it has been
    /// active some other way since `heard`, it hasn't left: this is then an
    /// ordinary drop.
    pub fn leave(mut self, heard: Instant) {
        self.release(Some(heard));
    }

    fn release(&mut self, left_at: Option<Instant>) {
        let Some(hold) = self.inner.take() else {
            return;
        };
        let Some(inner) = hold.presence.upgrade() else {
            return;
        };
        let mut state = inner.state();
        let Some(entry) = state.devices.get_mut(&hold.device_id) else {
            return;
        };
        if entry.serial != hold.serial {
            return;
        }
        entry.holds -= 1;
        if left_at.is_some_and(|heard| entry.last_active <= heard) {
            entry.left = true;
        }
        if entry.holds > 0 {
            return;
        }
        if entry.left {
            state.devices.remove(&hold.device_id);
            inner.publish(&state);
        } else {
            entry.last_active = entry.last_active.max(Instant::now());
            drop(state);
            // A new deadline, possibly the earliest.
            inner.wake.notify_one();
        }
    }
}

impl Drop for PresenceHold {
    fn drop(&mut self) {
        self.release(None);
    }
}

/// Router middleware, inside authentication: holds the request's device
/// in `presence` until the response body has been sent or dropped, so a
/// long audio stream keeps it connected the whole time.
pub(crate) async fn hold_while_in_flight(
    State(presence): State<DevicePresence>,
    request: Request,
    next: Next,
) -> Response {
    let hold = request
        .extensions()
        .get::<AuthedDevice>()
        .map(|device| presence.hold(&device.device_id));
    let response = next.run(request).await;
    match hold {
        Some(hold) if hold.is_holding() => limits::hold_until_sent(response, hold),
        _ => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: Duration = IDLE_WINDOW;

    fn ids(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// Lets the expiry task run after the clock moved.
    async fn settle() {
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_touched_device_expires_after_the_idle_window() {
        let presence = DevicePresence::default();
        presence.touch("phone");
        assert_eq!(presence.connected(), ids(&["phone"]));

        tokio::time::advance(IDLE - Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(presence.connected(), ids(&["phone"]));

        tokio::time::advance(Duration::from_secs(1)).await;
        settle().await;
        assert!(presence.connected().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_touch_restarts_the_window() {
        let presence = DevicePresence::default();
        presence.touch("phone");
        tokio::time::advance(IDLE / 2).await;
        presence.touch("phone");
        tokio::time::advance(IDLE / 2 + Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(presence.connected(), ids(&["phone"]));
        tokio::time::advance(IDLE / 2).await;
        settle().await;
        assert!(presence.connected().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_hold_keeps_a_device_connected_until_its_window_after_it() {
        let presence = DevicePresence::default();
        presence.touch("phone");
        let hold = presence.hold("phone");
        assert!(hold.is_holding());

        // A long stream: well past the window, still connected.
        tokio::time::advance(IDLE * 5).await;
        settle().await;
        assert_eq!(presence.connected(), ids(&["phone"]));

        drop(hold);
        tokio::time::advance(IDLE - Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(presence.connected(), ids(&["phone"]));
        tokio::time::advance(Duration::from_secs(1)).await;
        settle().await;
        assert!(presence.connected().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn the_last_of_several_holds_starts_the_window() {
        let presence = DevicePresence::default();
        presence.touch("phone");
        let first = presence.hold("phone");
        let second = presence.hold("phone");
        tokio::time::advance(IDLE * 2).await;
        drop(first);
        tokio::time::advance(IDLE * 2).await;
        settle().await;
        assert_eq!(presence.connected(), ids(&["phone"]));
        drop(second);
        tokio::time::advance(IDLE).await;
        settle().await;
        assert!(presence.connected().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn gone_drops_a_device_at_once_even_while_held() {
        let presence = DevicePresence::default();
        presence.touch("phone");
        presence.touch("tablet");
        let hold = presence.hold("phone");
        presence.gone("phone");
        assert_eq!(presence.connected(), ids(&["tablet"]));

        // A hold taken after the device went, as a request racing a revoke
        // would, holds nothing.
        assert!(!presence.hold("phone").is_holding());
        assert_eq!(presence.connected(), ids(&["tablet"]));

        // The device comes back on its next activity, and the old hold
        // dropping later leaves the new entry alone.
        presence.touch("phone");
        let fresh = presence.hold("phone");
        drop(hold);
        tokio::time::advance(IDLE * 2).await;
        settle().await;
        assert_eq!(presence.connected(), ids(&["phone"]));
        drop(fresh);
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_skips_the_idle_window() {
        let presence = DevicePresence::default();
        let mut changes = presence.subscribe();
        presence.touch("phone");
        presence.hold("phone").leave(Instant::now());
        assert!(presence.connected().is_empty());
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();

        // A later hold is the new entry's.
        presence.touch("phone");
        let hold = presence.hold("phone");
        assert!(hold.still_holding());
        presence.gone("phone");
        assert!(!hold.still_holding());
        presence.touch("phone");
        assert!(!hold.still_holding());
        hold.leave(Instant::now());
        assert_eq!(presence.connected(), ids(&["phone"]));
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_waits_for_other_holds() {
        let presence = DevicePresence::default();
        presence.touch("phone");
        let channel = presence.hold("phone");
        let request = presence.hold("phone");
        channel.leave(Instant::now());
        assert_eq!(presence.connected(), ids(&["phone"]));
        drop(request);
        assert!(presence.connected().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn activity_after_leaving_starts_a_window() {
        let presence = DevicePresence::default();
        presence.touch("phone");
        let channel = presence.hold("phone");
        let request = presence.hold("phone");
        channel.leave(Instant::now());
        // Another request while the first is still going.
        presence.touch("phone");
        drop(request);
        tokio::time::advance(IDLE - Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(presence.connected(), ids(&["phone"]));
        tokio::time::advance(Duration::from_secs(1)).await;
        settle().await;
        assert!(presence.connected().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn clear_drops_every_device() {
        let presence = DevicePresence::default();
        presence.touch("phone");
        presence.touch("tablet");
        let _hold = presence.hold("tablet");
        presence.clear();
        assert!(presence.connected().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn subscribers_hear_each_change_once() {
        let presence = DevicePresence::default();
        let mut changes = presence.subscribe();
        assert!(changes.borrow_and_update().is_empty());

        presence.touch("phone");
        assert!(changes.has_changed().unwrap());
        assert_eq!(*changes.borrow_and_update(), ids(&["phone"]));

        // Activity from a connected device changes nothing.
        presence.touch("phone");
        drop(presence.hold("phone"));
        assert!(!changes.has_changed().unwrap());

        presence.gone("nobody");
        presence.clear();
        assert_eq!(*changes.borrow_and_update(), BTreeSet::new());
        presence.clear();
        assert!(!changes.has_changed().unwrap());

        presence.touch("tablet");
        changes.changed().await.unwrap();
        assert_eq!(*changes.borrow_and_update(), ids(&["tablet"]));
        // Expiry is a change too.
        tokio::time::advance(IDLE).await;
        changes.changed().await.unwrap();
        assert!(changes.borrow_and_update().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn the_expiry_task_stops_when_nothing_is_left_and_restarts() {
        let presence = DevicePresence::default();
        presence.touch("phone");
        tokio::time::advance(IDLE).await;
        settle().await;
        assert!(!presence.inner.state().sweeping);

        presence.touch("phone");
        assert!(presence.inner.state().sweeping);
        tokio::time::advance(IDLE).await;
        settle().await;
        assert!(presence.connected().is_empty());
    }

    #[test]
    fn outside_a_runtime_devices_are_tracked_without_expiry() {
        let presence = DevicePresence::new(Duration::ZERO);
        presence.touch("phone");
        assert_eq!(presence.connected(), ids(&["phone"]));
        presence.gone("phone");
        assert!(presence.connected().is_empty());
    }
}
