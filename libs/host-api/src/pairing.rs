//! Pairing: the window during which a new device may pair, and the hook
//! that asks the user to confirm it.
//!
//! The window is closed by default. The host opens it while the user has
//! "Add device" open; [`PairingWindow::open`] makes a fresh one-time secret
//! for the QR code (a [`PairingInvite`](spiral_sync::PairingInvite)). A
//! device that presents the secret to `POST /v1/pair` waits while the host
//! asks the user through [`PairingConfirm`], and gets a token if they
//! approve.
//!
//! The window closes when it expires, once a device presents the right
//! secret and the user answers, after too many wrong secrets, or when the
//! host closes it. Opening it again replaces the secret. A UI follows it
//! with [`PairingWindow::subscribe`], which also says why it closed
//! ([`CloseReason`]).

use crate::devices::DeviceStore;
use ring::rand::{SecureRandom, SystemRandom};
use spiral_sync::{PairRefusedReason, PairingSecret};
use std::fmt;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

/// How long a pairing window stays open, how long the user has to confirm,
/// and how many wrong secrets close it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingConfig {
    /// From [`PairingWindow::open`] until the window closes unused.
    pub window_ttl: Duration,
    /// How long a device that presented the right secret waits for the
    /// user's answer. No answer in time is a decline. It runs from the
    /// moment the secret is accepted, so it may end after `window_ttl`.
    pub confirm_timeout: Duration,
    /// Wrong secrets that close the window. The secret has 256 bits, so
    /// guessing can't work; the cap stops a peer from hammering the window
    /// while it's open.
    pub max_wrong_secrets: u32,
}

impl Default for PairingConfig {
    fn default() -> Self {
        PairingConfig {
            window_ttl: Duration::from_secs(120),
            confirm_timeout: Duration::from_secs(60),
            max_wrong_secrets: 5,
        }
    }
}

/// What a just-opened window gives the host for the invite.
#[derive(Debug, Clone)]
pub struct OpenedWindow {
    pub secret: PairingSecret,
    /// When it closes if no device pairs.
    pub expires_at: Instant,
    /// This opening's [`WindowState::generation`].
    pub generation: u64,
}

/// Where a window stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowStatus {
    Closed,
    /// Waiting for a device to present the secret.
    Open {
        expires_at: Instant,
    },
    /// A device presented the secret and the host is asking the user.
    Confirming,
}

/// Why a window closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// Its time ran out before a device presented the secret. Only noticed
    /// when something reads the window, such as [`PairingWindow::status`].
    Expired,
    /// [`max_wrong_secrets`](PairingConfig::max_wrong_secrets) wrong secrets.
    TooManyWrongSecrets,
    /// A device presented the secret, the user approved, and it was stored.
    Paired,
    /// A device presented the secret and the user declined.
    Declined,
    /// A device presented the secret and the user didn't answer within
    /// [`confirm_timeout`](PairingConfig::confirm_timeout).
    NotConfirmed,
    /// A device presented the secret, then went away before it was paired.
    DeviceLeft,
    /// The user approved, but the device couldn't be stored.
    Failed,
    /// The host closed the window, or opened a new one.
    Closed,
    /// A device that is already paired scanned the code and presented its
    /// secret with its own token ([`PairingWindow::reconnect`]): it found
    /// the host again, and nothing was paired.
    /// [`WindowState::device_id`] says which.
    Reconnected,
}

/// A window's status, with what a UI needs to follow it: sent by
/// [`PairingWindow::subscribe`] on every change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowState {
    /// Bumped by every open, so a UI can tell its own opening (see
    /// [`OpenedWindow::generation`]) from a later one. A window keeps its
    /// generation when it closes.
    pub generation: u64,
    pub status: WindowStatus,
    /// Why this generation closed. `None` while it is open or confirming,
    /// and before the first open.
    pub close_reason: Option<CloseReason>,
    /// The paired device that closed it, for
    /// [`CloseReason::Reconnected`]; otherwise `None`.
    pub device_id: Option<Arc<str>>,
}

/// Why a device's attempt was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClaimError {
    /// No window is open, or it just expired.
    Closed,
    /// Not the secret. It counts toward the cap.
    WrongSecret,
    /// The secret being confirmed right now: another request with it is
    /// waiting for the user. Only a holder of the secret learns this.
    Busy,
}

enum Phase {
    Closed,
    Open {
        secret: [u8; 32],
        expires_at: Instant,
        wrong: u32,
    },
    /// The secret was presented; kept so a repeat of it can be told apart
    /// from a wrong one.
    Confirming {
        secret: [u8; 32],
    },
}

struct State {
    phase: Phase,
    /// Bumped by every open, so a claim can tell whether the window it
    /// consumed is still the current one (it must also still confirm).
    generation: u64,
    close_reason: Option<CloseReason>,
    /// [`WindowState::device_id`].
    closed_by: Option<Arc<str>>,
}

impl State {
    fn snapshot(&self) -> WindowState {
        WindowState {
            generation: self.generation,
            status: match self.phase {
                Phase::Closed => WindowStatus::Closed,
                Phase::Open { expires_at, .. } => WindowStatus::Open { expires_at },
                Phase::Confirming { .. } => WindowStatus::Confirming,
            },
            close_reason: self.close_reason,
            device_id: self.closed_by.clone(),
        }
    }

    fn close(&mut self, reason: CloseReason) {
        self.phase = Phase::Closed;
        self.close_reason = Some(reason);
        self.closed_by = None;
    }

    /// Whether the window `generation` opened still confirms: not closed or
    /// reopened since.
    fn is_claimed_by(&self, generation: u64) -> bool {
        self.generation == generation && matches!(self.phase, Phase::Confirming { .. })
    }
}

/// The pairing window. Share one between the host's UI, which opens and
/// closes it, and the router (see [`Pairing`]).
pub struct PairingWindow {
    config: PairingConfig,
    state: Mutex<State>,
    /// The latest [`WindowState`], replaced under the `state` lock.
    changes: watch::Sender<WindowState>,
    random: SystemRandom,
}

impl fmt::Debug for PairingWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingWindow")
            .field("config", &self.config)
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl Default for PairingWindow {
    fn default() -> Self {
        Self::new(PairingConfig::default())
    }
}

impl PairingWindow {
    /// A closed window.
    pub fn new(config: PairingConfig) -> Self {
        let state = State {
            phase: Phase::Closed,
            generation: 0,
            close_reason: None,
            closed_by: None,
        };
        PairingWindow {
            config,
            changes: watch::Sender::new(state.snapshot()),
            state: Mutex::new(state),
            random: SystemRandom::new(),
        }
    }

    /// The window's state now and on every change: open, confirming, and
    /// closed with its [`CloseReason`]. Expiry is noticed lazily; call
    /// [`status`](Self::status) at [`OpenedWindow::expires_at`] to have it
    /// sent on time. Carries no secret.
    pub fn subscribe(&self) -> watch::Receiver<WindowState> {
        self.changes.subscribe()
    }

    pub fn config(&self) -> &PairingConfig {
        &self.config
    }

    /// Opens the window with a new 256-bit secret, for
    /// [`window_ttl`](PairingConfig::window_ttl). Any earlier secret stops
    /// working, and a device waiting for confirmation under it will be
    /// refused whatever the user answers.
    pub fn open(&self) -> io::Result<OpenedWindow> {
        let mut secret = [0u8; 32];
        self.random
            .fill(&mut secret)
            .map_err(|_| io::Error::other("the system random number generator failed"))?;
        let expires_at = Instant::now() + self.config.window_ttl;
        let mut state = self.state();
        state.generation += 1;
        state.phase = Phase::Open {
            secret,
            expires_at,
            wrong: 0,
        };
        state.close_reason = None;
        state.closed_by = None;
        self.publish(&state);
        Ok(OpenedWindow {
            secret: PairingSecret::from_bytes(secret),
            expires_at,
            generation: state.generation,
        })
    }

    /// Closes the window. A device waiting for confirmation will be refused
    /// whatever the user answers.
    pub fn close(&self) {
        let mut state = self.state();
        if matches!(state.phase, Phase::Closed) {
            // Already closed: keep the reason it closed for.
            return;
        }
        state.close(CloseReason::Closed);
        self.publish(&state);
    }

    /// Closes the window opened as `generation`, checked and closed under
    /// one lock, so a later opening is left alone. `false` if that opening
    /// is no longer current or is closed already.
    pub fn close_if(&self, generation: u64) -> bool {
        let mut state = self.state();
        self.expire(&mut state);
        if state.generation != generation || matches!(state.phase, Phase::Closed) {
            return false;
        }
        state.close(CloseReason::Closed);
        self.publish(&state);
        true
    }

    pub fn status(&self) -> WindowStatus {
        let mut state = self.state();
        self.expire(&mut state);
        state.snapshot().status
    }

    /// Checks `presented` against the secret, in constant time. The right
    /// secret is consumed at once: the window moves to confirming, and
    /// closes when the returned [`Claim`] is answered or dropped. While it
    /// confirms, the same secret again is [`ClaimError::Busy`] and any other
    /// is [`ClaimError::Closed`], without counting toward the cap.
    pub(crate) fn claim(self: &Arc<Self>, presented: &PairingSecret) -> Result<Claim, ClaimError> {
        let mut state = self.state();
        self.expire(&mut state);
        let max_wrong = self.config.max_wrong_secrets;
        match &mut state.phase {
            Phase::Closed => Err(ClaimError::Closed),
            Phase::Confirming { secret } => {
                if constant_time_eq::constant_time_eq_32(secret, presented.as_bytes()) {
                    Err(ClaimError::Busy)
                } else {
                    Err(ClaimError::Closed)
                }
            }
            Phase::Open { secret, wrong, .. } => {
                if constant_time_eq::constant_time_eq_32(secret, presented.as_bytes()) {
                    let secret = *secret;
                    state.phase = Phase::Confirming { secret };
                    self.publish(&state);
                    Ok(Claim {
                        window: Arc::clone(self),
                        generation: state.generation,
                        finished: false,
                    })
                } else {
                    *wrong += 1;
                    if *wrong >= max_wrong {
                        tracing::warn!(attempts = *wrong, "too many wrong pairing secrets");
                        state.close(CloseReason::TooManyWrongSecrets);
                        self.publish(&state);
                    }
                    Err(ClaimError::WrongSecret)
                }
            }
        }
    }

    /// A paired device, `device_id`, scanned the code to find the host again
    /// and presents the secret with its own token. The right secret closes
    /// the window as [`CloseReason::Reconnected`], naming the device, so the
    /// host's UI can say it reconnected. A wrong one counts toward the cap,
    /// as a pairing's would. A window confirming a pairing is left alone.
    pub(crate) fn reconnect(
        &self,
        presented: &PairingSecret,
        device_id: &str,
    ) -> Result<(), ClaimError> {
        let mut state = self.state();
        self.expire(&mut state);
        let max_wrong = self.config.max_wrong_secrets;
        match &mut state.phase {
            Phase::Closed | Phase::Confirming { .. } => Err(ClaimError::Closed),
            Phase::Open { secret, wrong, .. } => {
                if constant_time_eq::constant_time_eq_32(secret, presented.as_bytes()) {
                    state.close(CloseReason::Reconnected);
                    state.closed_by = Some(device_id.into());
                    self.publish(&state);
                    Ok(())
                } else {
                    *wrong += 1;
                    if *wrong >= max_wrong {
                        tracing::warn!(attempts = *wrong, "too many wrong pairing secrets");
                        state.close(CloseReason::TooManyWrongSecrets);
                        self.publish(&state);
                    }
                    Err(ClaimError::WrongSecret)
                }
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sends the state to subscribers. Called with the lock held, so they
    /// see changes in order.
    fn publish(&self, state: &State) {
        self.changes.send_replace(state.snapshot());
    }

    /// Closes an open window whose time is up.
    fn expire(&self, state: &mut State) {
        if let Phase::Open { expires_at, .. } = state.phase {
            if Instant::now() >= expires_at {
                tracing::info!("the pairing window expired");
                state.close(CloseReason::Expired);
                self.publish(state);
            }
        }
    }

    /// Whether the window `generation` opened still confirms: not closed or
    /// reopened since.
    fn still_claimed(&self, generation: u64) -> bool {
        self.state().is_claimed_by(generation)
    }

    /// Closes the window `generation` opened, if it still confirms.
    fn close_claimed(&self, generation: u64, reason: CloseReason) -> bool {
        let mut state = self.state();
        let current = state.is_claimed_by(generation);
        if current {
            state.close(reason);
            self.publish(&state);
        }
        current
    }
}

/// A device's accepted secret, while the user decides.
pub(crate) struct Claim {
    window: Arc<PairingWindow>,
    generation: u64,
    finished: bool,
}

/// How the wait for the user ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Approved,
    Declined,
    /// No answer within [`confirm_timeout`](PairingConfig::confirm_timeout).
    TimedOut,
    /// The host closed or reopened the window first (see
    /// [`Claim::window_left`]).
    WindowLeft,
}

impl Claim {
    /// Resolves once the window is no longer this claim's: the host closed
    /// or reopened it. A pairing waiting for the user stops waiting then.
    pub async fn window_left(&self) {
        let mut changes = self.window.subscribe();
        let _ = changes
            .wait_for(|state| {
                state.generation != self.generation || state.status != WindowStatus::Confirming
            })
            .await;
    }

    /// Settles the answer. A decline, or no answer, closes the window with
    /// that reason. An approval keeps it busy, and returns the [`Approval`]
    /// that stores the device and closes it. `Err` says why the pairing must
    /// not go on. An approval for a window the host closed or reopened since
    /// the secret was accepted is [`PairRefusedReason::WindowClosed`], and
    /// so is no answer: the host moved on before time ran out. A decline is
    /// [`PairRefusedReason::Declined`] either way: the user said no.
    pub fn answer(mut self, answer: Answer) -> Result<Approval, PairRefusedReason> {
        self.finished = true;
        let (reason, refused) = match answer {
            Answer::Approved => {
                if self.window.still_claimed(self.generation) {
                    return Ok(Approval {
                        window: Arc::clone(&self.window),
                        generation: self.generation,
                        settled: false,
                    });
                }
                return Err(PairRefusedReason::WindowClosed);
            }
            Answer::Declined => (CloseReason::Declined, PairRefusedReason::Declined),
            Answer::TimedOut => (CloseReason::NotConfirmed, PairRefusedReason::TimedOut),
            Answer::WindowLeft => return Err(PairRefusedReason::WindowClosed),
        };
        let current = self.window.close_claimed(self.generation, reason);
        if !current && answer == Answer::TimedOut {
            return Err(PairRefusedReason::WindowClosed);
        }
        Err(refused)
    }
}

impl Drop for Claim {
    /// The request went away (the client disconnected, or the request timed
    /// out) before it finished: close the window so it doesn't stay busy.
    fn drop(&mut self) {
        if !self.finished {
            self.window
                .close_claimed(self.generation, CloseReason::DeviceLeft);
        }
    }
}

/// An approved [`Claim`], until [`store`](Self::store) adds the device.
/// Dropped unused, it closes the window as [`CloseReason::Failed`].
pub(crate) struct Approval {
    window: Arc<PairingWindow>,
    generation: u64,
    settled: bool,
}

/// Why [`Approval::store`] stored nothing.
#[derive(Debug)]
pub(crate) enum StoreError<E> {
    /// The host closed or reopened the window since the secret was accepted.
    WindowClosed,
    /// Storing failed. The window closed as [`CloseReason::Failed`].
    Failed(E),
}

impl Approval {
    /// Stores the device with `store` and closes the window as paired, as
    /// one step under the window's lock: the host can't close or reopen the
    /// window in between, so a device is stored only by a pairing that
    /// closes as [`CloseReason::Paired`], and a pairing refused for any
    /// reason leaves no device behind. `store` runs only while the window
    /// is still the one the secret opened, and must be quick: it blocks
    /// everything else that touches the window.
    pub fn store<T, E>(mut self, store: impl FnOnce() -> Result<T, E>) -> Result<T, StoreError<E>> {
        self.settled = true;
        let mut state = self.window.state();
        if !state.is_claimed_by(self.generation) {
            return Err(StoreError::WindowClosed);
        }
        let stored = store();
        state.close(if stored.is_ok() {
            CloseReason::Paired
        } else {
            CloseReason::Failed
        });
        self.window.publish(&state);
        stored.map_err(StoreError::Failed)
    }
}

impl Drop for Approval {
    fn drop(&mut self) {
        if !self.settled {
            self.window
                .close_claimed(self.generation, CloseReason::Failed);
        }
    }
}

/// A boxed future from a [`PairingConfirm`].
pub type ConfirmFuture<'a> = Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

/// Asks the user whether a device may pair, such as by showing
/// "Pair <name>?" on the host with the check code. The host implements it.
///
/// Resolve `true` to approve. The future is dropped unanswered when
/// [`confirm_timeout`](PairingConfig::confirm_timeout) passes or the device
/// disconnects: dismiss the prompt then. The name is already cleaned
/// ([`clean_device_name`](spiral_sync::clean_device_name)), but it comes from
/// the device: show it as plain text.
///
/// `check_code` is the [`pairing_check_code`](spiral_sync::pairing_check_code)
/// of this request: 4 digits the device shows too. Show it with the question,
/// so the user can see the request is from the device in their hand.
///
/// `replaces` is the name of the device this one would replace: the same
/// install paired before ([`PairRequest::install_id`](spiral_sync::PairRequest)),
/// whose token stops working once this one is stored. Say so with the
/// question. Like `device_name`, show it as plain text.
pub trait PairingConfirm: Send + Sync + 'static {
    fn confirm<'a>(
        &'a self,
        device_name: &'a str,
        check_code: &'a str,
        replaces: Option<&'a str>,
    ) -> ConfirmFuture<'a>;
}

/// Approves every device without asking. For tests only: a host that uses
/// it lets anyone who sees the QR code pair.
#[derive(Debug, Clone, Copy, Default)]
pub struct ApproveEveryDevice;

impl PairingConfirm for ApproveEveryDevice {
    fn confirm<'a>(
        &'a self,
        _device_name: &'a str,
        _check_code: &'a str,
        _replaces: Option<&'a str>,
    ) -> ConfirmFuture<'a> {
        Box::pin(std::future::ready(true))
    }
}

/// What `POST /v1/pair` needs, set with
/// [`HostApi::with_pairing`](crate::HostApi::with_pairing). The host keeps
/// clones of the window, to open and close it, and of the store, to list
/// and revoke devices.
#[derive(Clone)]
pub struct Pairing {
    pub window: Arc<PairingWindow>,
    /// Where paired devices go. Use the same store for
    /// [`DeviceAuth`](crate::DeviceAuth), so a new device's token works at
    /// once.
    pub devices: Arc<DeviceStore>,
    pub confirm: Arc<dyn PairingConfirm>,
    /// The name the host goes by, sent to the device once it pairs.
    pub host_name: String,
}

impl Pairing {
    pub fn new(
        window: Arc<PairingWindow>,
        devices: Arc<DeviceStore>,
        confirm: impl PairingConfirm,
        host_name: impl Into<String>,
    ) -> Self {
        Pairing {
            window,
            devices,
            confirm: Arc::new(confirm),
            host_name: host_name.into(),
        }
    }
}

impl fmt::Debug for Pairing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pairing")
            .field("window", &self.window)
            .field("devices", &self.devices)
            .field("host_name", &self.host_name)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(config: PairingConfig) -> Arc<PairingWindow> {
        Arc::new(PairingWindow::new(config))
    }

    fn wrong() -> PairingSecret {
        PairingSecret::from_bytes([0; 32])
    }

    fn reason(window: &PairingWindow) -> Option<CloseReason> {
        window.subscribe().borrow().close_reason
    }

    fn store(approval: Approval) -> Result<(), StoreError<()>> {
        approval.store(|| Ok(()))
    }

    #[test]
    fn a_new_window_is_closed() {
        let window = window(PairingConfig::default());
        assert_eq!(window.status(), WindowStatus::Closed);
        assert!(matches!(window.claim(&wrong()), Err(ClaimError::Closed)));
    }

    #[test]
    fn the_secret_works_once() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        let claim = window.claim(&opened.secret).unwrap();
        assert_eq!(window.status(), WindowStatus::Confirming);
        assert!(matches!(
            window.claim(&opened.secret),
            Err(ClaimError::Busy)
        ));
        // Without the secret, confirming looks the same as closed.
        assert!(matches!(window.claim(&wrong()), Err(ClaimError::Closed)));
        assert!(store(claim.answer(Answer::Approved).unwrap()).is_ok());
        assert_eq!(window.status(), WindowStatus::Closed);
        assert!(matches!(
            window.claim(&opened.secret),
            Err(ClaimError::Closed)
        ));
    }

    #[test]
    fn a_dropped_claim_closes_the_window() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        drop(window.claim(&opened.secret).unwrap());
        assert_eq!(window.status(), WindowStatus::Closed);
    }

    #[test]
    fn reopening_replaces_the_secret_and_orphans_a_claim() {
        let window = window(PairingConfig::default());
        let first = window.open().unwrap();
        let claim = window.claim(&first.secret).unwrap();
        let second = window.open().unwrap();
        assert_ne!(first.secret, second.secret);
        // The old claim can't close the new window, and is told so.
        assert!(matches!(
            claim.answer(Answer::Approved),
            Err(PairRefusedReason::WindowClosed)
        ));
        assert!(matches!(window.status(), WindowStatus::Open { .. }));
        assert!(matches!(
            window.claim(&first.secret),
            Err(ClaimError::WrongSecret)
        ));
        let _ = window
            .claim(&second.secret)
            .unwrap()
            .answer(Answer::Declined);
    }

    #[test]
    fn closing_refuses_a_waiting_claim() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        let claim = window.claim(&opened.secret).unwrap();
        window.close();
        assert!(matches!(
            claim.answer(Answer::Approved),
            Err(PairRefusedReason::WindowClosed)
        ));
        assert_eq!(window.status(), WindowStatus::Closed);
        assert_eq!(reason(&window), Some(CloseReason::Closed));
    }

    #[test]
    fn too_many_wrong_secrets_close_the_window() {
        let window = window(PairingConfig {
            max_wrong_secrets: 3,
            ..PairingConfig::default()
        });
        let opened = window.open().unwrap();
        for _ in 0..2 {
            assert!(matches!(
                window.claim(&wrong()),
                Err(ClaimError::WrongSecret)
            ));
        }
        assert!(matches!(window.status(), WindowStatus::Open { .. }));
        assert!(matches!(
            window.claim(&wrong()),
            Err(ClaimError::WrongSecret)
        ));
        assert_eq!(window.status(), WindowStatus::Closed);
        assert!(matches!(
            window.claim(&opened.secret),
            Err(ClaimError::Closed)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn the_window_expires() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        assert_eq!(
            opened.expires_at,
            Instant::now() + PairingConfig::default().window_ttl
        );
        tokio::time::advance(Duration::from_secs(119)).await;
        assert!(matches!(window.status(), WindowStatus::Open { .. }));
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(window.status(), WindowStatus::Closed);
        assert!(matches!(
            window.claim(&opened.secret),
            Err(ClaimError::Closed)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_claim_outlives_the_window_ttl() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        tokio::time::advance(Duration::from_secs(110)).await;
        let claim = window.claim(&opened.secret).unwrap();
        tokio::time::advance(Duration::from_secs(30)).await;
        assert_eq!(window.status(), WindowStatus::Confirming);
        assert!(claim.answer(Answer::Approved).is_ok());
    }

    #[test]
    fn secrets_are_fresh_and_never_shown() {
        let window = window(PairingConfig::default());
        let a = window.open().unwrap().secret;
        let b = window.open().unwrap().secret;
        assert_ne!(a, b);
        assert!(!format!("{window:?}").contains(&b.to_base64url()));
    }

    #[test]
    fn subscribers_see_each_change_and_why_it_closed() {
        let window = window(PairingConfig::default());
        let mut changes = window.subscribe();
        assert_eq!(
            *changes.borrow_and_update(),
            WindowState {
                generation: 0,
                status: WindowStatus::Closed,
                close_reason: None,
                device_id: None,
            }
        );

        let opened = window.open().unwrap();
        let state = changes.borrow_and_update().clone();
        assert_eq!(state.generation, opened.generation);
        assert_eq!(
            state.status,
            WindowStatus::Open {
                expires_at: opened.expires_at
            }
        );
        assert_eq!(state.close_reason, None);

        let claim = window.claim(&opened.secret).unwrap();
        assert_eq!(changes.borrow_and_update().status, WindowStatus::Confirming);
        assert!(store(claim.answer(Answer::Approved).unwrap()).is_ok());
        let state = changes.borrow_and_update().clone();
        assert_eq!(state.status, WindowStatus::Closed);
        assert_eq!(state.close_reason, Some(CloseReason::Paired));
        // Still the generation the UI opened.
        assert_eq!(state.generation, opened.generation);
    }

    #[test]
    fn each_answer_closes_with_its_reason() {
        let window = window(PairingConfig::default());
        let cases = [
            (
                Answer::Declined,
                CloseReason::Declined,
                PairRefusedReason::Declined,
            ),
            (
                Answer::TimedOut,
                CloseReason::NotConfirmed,
                PairRefusedReason::TimedOut,
            ),
        ];
        for (answer, expected, refused) in cases {
            let opened = window.open().unwrap();
            assert_eq!(
                window.claim(&opened.secret).unwrap().answer(answer).err(),
                Some(refused)
            );
            assert_eq!(window.status(), WindowStatus::Closed);
            assert_eq!(reason(&window), Some(expected));
        }
    }

    #[test]
    fn answers_after_the_host_closed_the_window_say_so() {
        let window = window(PairingConfig::default());
        let cases = [
            (Answer::Approved, PairRefusedReason::WindowClosed),
            (Answer::TimedOut, PairRefusedReason::WindowClosed),
            (Answer::WindowLeft, PairRefusedReason::WindowClosed),
            // The user said no, whatever the window did meanwhile.
            (Answer::Declined, PairRefusedReason::Declined),
        ];
        for (answer, refused) in cases {
            let opened = window.open().unwrap();
            let claim = window.claim(&opened.secret).unwrap();
            window.close();
            assert_eq!(claim.answer(answer).err(), Some(refused));
            assert_eq!(reason(&window), Some(CloseReason::Closed));
        }
    }

    #[tokio::test]
    async fn window_left_resolves_on_close_or_reopen_only() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        let claim = window.claim(&opened.secret).unwrap();
        let waiting = tokio::time::timeout(Duration::from_millis(20), claim.window_left()).await;
        assert!(waiting.is_err(), "still confirming");
        window.open().unwrap();
        tokio::time::timeout(Duration::from_secs(1), claim.window_left())
            .await
            .unwrap();
        drop(claim);
        // The new window is left alone.
        assert!(matches!(window.status(), WindowStatus::Open { .. }));
    }

    #[test]
    fn an_approval_keeps_the_window_busy_until_stored() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        let approval = window
            .claim(&opened.secret)
            .unwrap()
            .answer(Answer::Approved)
            .unwrap();
        assert_eq!(window.status(), WindowStatus::Confirming);
        assert!(matches!(
            window.claim(&opened.secret),
            Err(ClaimError::Busy)
        ));
        // Storing failed.
        drop(approval);
        assert_eq!(window.status(), WindowStatus::Closed);
        assert_eq!(reason(&window), Some(CloseReason::Failed));
    }

    #[test]
    fn a_device_that_leaves_closes_the_window_as_left() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        drop(window.claim(&opened.secret).unwrap());
        assert_eq!(reason(&window), Some(CloseReason::DeviceLeft));
    }

    #[test]
    fn too_many_wrong_secrets_say_so() {
        let window = window(PairingConfig {
            max_wrong_secrets: 1,
            ..PairingConfig::default()
        });
        window.open().unwrap();
        let _ = window.claim(&wrong());
        assert_eq!(reason(&window), Some(CloseReason::TooManyWrongSecrets));
    }

    #[tokio::test(start_paused = true)]
    async fn expiry_is_sent_once_noticed() {
        let window = window(PairingConfig::default());
        let mut changes = window.subscribe();
        window.open().unwrap();
        changes.mark_unchanged();
        tokio::time::advance(PairingConfig::default().window_ttl).await;
        // Lazy: nothing is sent until something reads the window.
        assert!(!changes.has_changed().unwrap());
        assert_eq!(window.status(), WindowStatus::Closed);
        assert!(changes.has_changed().unwrap());
        assert_eq!(
            changes.borrow_and_update().close_reason,
            Some(CloseReason::Expired)
        );
    }

    #[test]
    fn closing_keeps_the_reason_of_a_window_already_closed() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        let _ = window
            .claim(&opened.secret)
            .unwrap()
            .answer(Answer::Declined);
        let generation = window.subscribe().borrow().generation;
        window.close();
        let state = window.subscribe().borrow().clone();
        assert_eq!(state.close_reason, Some(CloseReason::Declined));
        assert_eq!(state.generation, generation);

        window.open().unwrap();
        assert_eq!(reason(&window), None);
        window.close();
        assert_eq!(reason(&window), Some(CloseReason::Closed));
    }

    #[test]
    fn a_close_after_approval_refuses_the_pairing_and_stores_nothing() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        let approval = window
            .claim(&opened.secret)
            .unwrap()
            .answer(Answer::Approved)
            .unwrap();
        window.close();
        let mut called = false;
        let stored = approval.store(|| {
            called = true;
            Ok::<_, ()>(())
        });
        assert!(matches!(stored, Err(StoreError::WindowClosed)));
        assert!(!called, "nothing is stored for a closed window");
        assert_eq!(reason(&window), Some(CloseReason::Closed));
    }

    #[test]
    fn a_reopen_after_approval_refuses_the_pairing_and_keeps_the_new_window() {
        let window = window(PairingConfig::default());
        let first = window.open().unwrap();
        let approval = window
            .claim(&first.secret)
            .unwrap()
            .answer(Answer::Approved)
            .unwrap();
        let second = window.open().unwrap();
        assert!(matches!(store(approval), Err(StoreError::WindowClosed)));
        assert!(matches!(window.status(), WindowStatus::Open { .. }));
        assert_eq!(reason(&window), None);
        let _ = window
            .claim(&second.secret)
            .unwrap()
            .answer(Answer::Declined);
    }

    #[test]
    fn a_failed_store_closes_the_window_as_failed() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        let approval = window
            .claim(&opened.secret)
            .unwrap()
            .answer(Answer::Approved)
            .unwrap();
        assert!(matches!(
            approval.store(|| Err::<(), _>("disk full")),
            Err(StoreError::Failed("disk full"))
        ));
        assert_eq!(reason(&window), Some(CloseReason::Failed));
    }

    #[test]
    fn a_paired_device_reconnecting_closes_the_window_naming_it() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        window.reconnect(&opened.secret, "dev-1").unwrap();
        let state = window.subscribe().borrow().clone();
        assert_eq!(state.status, WindowStatus::Closed);
        assert_eq!(state.close_reason, Some(CloseReason::Reconnected));
        assert_eq!(state.device_id.as_deref(), Some("dev-1"));
        assert_eq!(state.generation, opened.generation);
        // The code is spent.
        assert!(matches!(
            window.reconnect(&opened.secret, "dev-1"),
            Err(ClaimError::Closed)
        ));
        // A new code forgets who closed the last one.
        window.open().unwrap();
        assert_eq!(window.subscribe().borrow().device_id, None);
    }

    #[test]
    fn a_wrong_secret_to_reconnect_counts_toward_the_cap() {
        let window = window(PairingConfig {
            max_wrong_secrets: 2,
            ..PairingConfig::default()
        });
        window.open().unwrap();
        assert!(matches!(
            window.reconnect(&wrong(), "dev-1"),
            Err(ClaimError::WrongSecret)
        ));
        assert!(matches!(window.status(), WindowStatus::Open { .. }));
        let _ = window.claim(&wrong());
        assert_eq!(reason(&window), Some(CloseReason::TooManyWrongSecrets));
        assert_eq!(window.subscribe().borrow().device_id, None);
    }

    #[test]
    fn reconnecting_leaves_a_confirming_window_alone() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        let claim = window.claim(&opened.secret).unwrap();
        assert!(matches!(
            window.reconnect(&opened.secret, "dev-1"),
            Err(ClaimError::Closed)
        ));
        assert_eq!(window.status(), WindowStatus::Confirming);
        let _ = claim.answer(Answer::Declined);
    }

    #[test]
    fn close_if_closes_only_its_own_generation() {
        let window = window(PairingConfig::default());
        let first = window.open().unwrap();
        let second = window.open().unwrap();
        assert!(!window.close_if(first.generation));
        assert!(matches!(window.status(), WindowStatus::Open { .. }));
        assert!(window.close_if(second.generation));
        assert_eq!(reason(&window), Some(CloseReason::Closed));
        // Closed already.
        assert!(!window.close_if(second.generation));
    }
}
