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
//! secret (whatever the user then decides), after too many wrong secrets,
//! or when the host closes it. Opening it again replaces the secret.

use crate::devices::DeviceStore;
use ring::rand::{SecureRandom, SystemRandom};
use spiral_sync::PairingSecret;
use std::fmt;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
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
    /// Bumped by every open and close, so a claim can tell whether the
    /// window it consumed is still the current one.
    generation: u64,
}

/// The pairing window. Share one between the host's UI, which opens and
/// closes it, and the router (see [`Pairing`]).
pub struct PairingWindow {
    config: PairingConfig,
    state: Mutex<State>,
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
        PairingWindow {
            config,
            state: Mutex::new(State {
                phase: Phase::Closed,
                generation: 0,
            }),
            random: SystemRandom::new(),
        }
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
        Ok(OpenedWindow {
            secret: PairingSecret::from_bytes(secret),
            expires_at,
        })
    }

    /// Closes the window. A device waiting for confirmation will be refused
    /// whatever the user answers.
    pub fn close(&self) {
        let mut state = self.state();
        state.generation += 1;
        state.phase = Phase::Closed;
    }

    pub fn status(&self) -> WindowStatus {
        let mut state = self.state();
        expire(&mut state);
        match state.phase {
            Phase::Closed => WindowStatus::Closed,
            Phase::Open { expires_at, .. } => WindowStatus::Open { expires_at },
            Phase::Confirming { .. } => WindowStatus::Confirming,
        }
    }

    /// Checks `presented` against the secret, in constant time. The right
    /// secret is consumed at once: the window moves to confirming, and
    /// closes when the returned [`Claim`] is finished or dropped. While it
    /// confirms, the same secret again is [`ClaimError::Busy`] and any other
    /// is [`ClaimError::Closed`], without counting toward the cap.
    pub(crate) fn claim(self: &Arc<Self>, presented: &PairingSecret) -> Result<Claim, ClaimError> {
        let mut state = self.state();
        expire(&mut state);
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
                    Ok(Claim {
                        window: Arc::clone(self),
                        generation: state.generation,
                        finished: false,
                    })
                } else {
                    *wrong += 1;
                    if *wrong >= max_wrong {
                        tracing::warn!(attempts = *wrong, "too many wrong pairing secrets");
                        state.phase = Phase::Closed;
                    }
                    Err(ClaimError::WrongSecret)
                }
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Closes an open window whose time is up.
fn expire(state: &mut State) {
    if let Phase::Open { expires_at, .. } = state.phase {
        if Instant::now() >= expires_at {
            tracing::info!("the pairing window expired");
            state.phase = Phase::Closed;
        }
    }
}

/// A device's accepted secret, while the user decides.
pub(crate) struct Claim {
    window: Arc<PairingWindow>,
    generation: u64,
    finished: bool,
}

impl Claim {
    /// Closes the window. `false` if the host closed or reopened it since
    /// the secret was accepted, in which case this pairing must not go on.
    pub fn finish(mut self) -> bool {
        self.close()
    }

    fn close(&mut self) -> bool {
        self.finished = true;
        let mut state = self.window.state();
        let current =
            state.generation == self.generation && matches!(state.phase, Phase::Confirming { .. });
        if current {
            state.phase = Phase::Closed;
        }
        current
    }
}

impl Drop for Claim {
    /// The request went away (the client disconnected, or the request timed
    /// out) before it finished: close the window so it doesn't stay busy.
    fn drop(&mut self) {
        if !self.finished {
            self.close();
        }
    }
}

/// A boxed future from a [`PairingConfirm`].
pub type ConfirmFuture<'a> = Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

/// Asks the user whether a device may pair, such as by showing
/// "Pair <name>?" on the host. The host implements it.
///
/// Resolve `true` to approve. The future is dropped unanswered when
/// [`confirm_timeout`](PairingConfig::confirm_timeout) passes or the device
/// disconnects: dismiss the prompt then. The name is already cleaned
/// ([`clean_device_name`](spiral_sync::clean_device_name)), but it comes from
/// the device: show it as plain text.
pub trait PairingConfirm: Send + Sync + 'static {
    fn confirm<'a>(&'a self, device_name: &'a str) -> ConfirmFuture<'a>;
}

/// Approves every device without asking. For tests only: a host that uses
/// it lets anyone who sees the QR code pair.
#[derive(Debug, Clone, Copy, Default)]
pub struct ApproveEveryDevice;

impl PairingConfirm for ApproveEveryDevice {
    fn confirm<'a>(&'a self, _device_name: &'a str) -> ConfirmFuture<'a> {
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
        assert!(claim.finish());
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
        assert!(!claim.finish());
        assert!(matches!(window.status(), WindowStatus::Open { .. }));
        assert!(matches!(
            window.claim(&first.secret),
            Err(ClaimError::WrongSecret)
        ));
        window.claim(&second.secret).unwrap().finish();
    }

    #[test]
    fn closing_refuses_a_waiting_claim() {
        let window = window(PairingConfig::default());
        let opened = window.open().unwrap();
        let claim = window.claim(&opened.secret).unwrap();
        window.close();
        assert!(!claim.finish());
        assert_eq!(window.status(), WindowStatus::Closed);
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
        assert!(claim.finish());
    }

    #[test]
    fn secrets_are_fresh_and_never_shown() {
        let window = window(PairingConfig::default());
        let a = window.open().unwrap().secret;
        let b = window.open().unwrap().secret;
        assert_ne!(a, b);
        assert!(!format!("{window:?}").contains(&b.to_base64url()));
    }
}
