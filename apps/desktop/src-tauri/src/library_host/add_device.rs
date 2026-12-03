//! Settings › Devices › Connect a device: the pairing invite shown as a QR
//! code, and the "Pair <name>?" prompt that answers [`PairingConfirm`]. A
//! paired device scans the same invite to learn the host's addresses again.
//!
//! The invite's secret goes only to the Connect a device dialog, in the answer to
//! [`LibraryHost::open_pairing`]. It is never logged, saved or sent in an
//! event. [`PAIRING_EVENT`] tells the dialog how the window stands and why
//! it closed; [`PAIRING_REQUEST_EVENT`] asks it, and tells it to dismiss.

use super::{is_lan_address, HostError, HostStatus, LibraryHost};
use qrcode::{Color, EcLevel, QrCode};
use serde::Serialize;
use spiral_host_api::{
    CloseReason, ConfirmFuture, PairingConfirm, PairingWindow, WindowState, WindowStatus,
};
use spiral_sync::{PairingInvite, PairingSecret, MAX_INVITE_HOSTS};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::Instant;

/// Emitted with a [`PairingWindowEvent`] whenever the window changes.
pub const PAIRING_EVENT: &str = "library-host://pairing";

/// Emitted with a [`PairingRequestEvent`]: a device asks to pair, or the
/// question went away unanswered.
pub const PAIRING_REQUEST_EVENT: &str = "library-host://pairing-request";

/// What the Connect a device dialog gets when it opens the window. Holds the
/// secret, so it has no `Debug` and goes nowhere but the dialog.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingInviteInfo {
    /// Matches [`PairingWindowEvent::generation`] for this opening.
    pub generation: u64,
    /// The QR code's text, `spiral://pair?...`.
    pub uri: String,
    pub qr: QrMatrix,
    /// From now until the window closes unused.
    pub expires_in_ms: u64,
}

/// A QR code's modules, row by row, `true` for dark. No quiet zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
    /// The square in the middle left clear for the brandmark. The code's
    /// error correction rebuilds the modules under it.
    pub logo: QrRegion,
}

/// A square of modules: its top-left corner and side, in modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct QrRegion {
    pub x: usize,
    pub y: usize,
    pub size: usize,
}

/// How much of the code's side the brandmark's square takes: about 6% of
/// the code, well under the quarter of codewords quartile error correction
/// recovers.
const LOGO_SIDE: f64 = 0.24;

/// The centred square for the brandmark: the same parity as the code, so it
/// sits exactly in the middle.
fn logo_region(size: usize) -> QrRegion {
    let mut side = (size as f64 * LOGO_SIDE).floor() as usize;
    if side % 2 != size % 2 {
        side -= 1;
    }
    let x = (size - side) / 2;
    QrRegion {
        x,
        y: x,
        size: side,
    }
}

/// The window's state, for the dialog. Never carries the secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingWindowEvent {
    pub generation: u64,
    pub state: PairingWindowState,
    /// Why it closed, once it has.
    pub reason: Option<PairingCloseReason>,
    /// The paired device that scanned the code, for
    /// [`PairingCloseReason::Reconnected`].
    pub device_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PairingWindowState {
    Open,
    Confirming,
    Closed,
}

/// [`CloseReason`], for the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PairingCloseReason {
    Expired,
    TooManyWrongCodes,
    Paired,
    Declined,
    NotConfirmed,
    DeviceLeft,
    /// A device already paired scanned it to find the host again.
    Reconnected,
    Failed,
    /// The host closed it: the dialog closed, or the host stopped.
    Closed,
}

impl From<CloseReason> for PairingCloseReason {
    fn from(reason: CloseReason) -> Self {
        match reason {
            CloseReason::Expired => Self::Expired,
            CloseReason::TooManyWrongSecrets => Self::TooManyWrongCodes,
            CloseReason::Paired => Self::Paired,
            CloseReason::Declined => Self::Declined,
            CloseReason::NotConfirmed => Self::NotConfirmed,
            CloseReason::DeviceLeft => Self::DeviceLeft,
            CloseReason::Reconnected => Self::Reconnected,
            CloseReason::Failed => Self::Failed,
            CloseReason::Closed => Self::Closed,
        }
    }
}

impl From<WindowState> for PairingWindowEvent {
    fn from(state: WindowState) -> Self {
        PairingWindowEvent {
            generation: state.generation,
            state: match state.status {
                WindowStatus::Closed => PairingWindowState::Closed,
                WindowStatus::Open { .. } => PairingWindowState::Open,
                WindowStatus::Confirming => PairingWindowState::Confirming,
            },
            reason: state.close_reason.map(PairingCloseReason::from),
            device_id: state.device_id.map(|id| id.to_string()),
        }
    }
}

/// The addresses an invite lists: the running status's LAN addresses,
/// checked again (never loopback or link-local), at most
/// [`MAX_INVITE_HOSTS`].
pub fn invite_hosts(status: &HostStatus) -> Result<(Vec<IpAddr>, u16), HostError> {
    let port = match (status.running, status.port) {
        (true, Some(port)) => port,
        _ => return Err(HostError::NotRunning),
    };
    let mut hosts: Vec<IpAddr> = status
        .addresses
        .iter()
        .filter_map(|address| address.parse().ok())
        .filter(is_lan_address)
        .collect();
    hosts.dedup();
    hosts.truncate(MAX_INVITE_HOSTS);
    if hosts.is_empty() {
        return Err(HostError::NoAddresses);
    }
    Ok((hosts, port))
}

/// The invite for a window just opened with `secret`.
pub fn build_invite(
    status: &HostStatus,
    spki_sha256: [u8; 32],
    local_name: Option<String>,
    secret: PairingSecret,
) -> Result<PairingInvite, HostError> {
    let (hosts, port) = invite_hosts(status)?;
    Ok(PairingInvite {
        hosts,
        port,
        spki_sha256,
        local_name,
        secret,
    })
}

/// `text` as a QR code, at quartile error correction so the brandmark can
/// cover its middle ([`QrMatrix::logo`]) and a phone still reads it off a screen at
/// an angle.
pub fn qr_matrix(text: &str) -> Result<QrMatrix, HostError> {
    let code =
        QrCode::with_error_correction_level(text, EcLevel::Q).map_err(|e| HostError::Other {
            message: format!("couldn't make the QR code: {e}"),
        })?;
    let size = code.width();
    Ok(QrMatrix {
        size,
        logo: logo_region(size),
        modules: code
            .into_colors()
            .into_iter()
            .map(|c| c == Color::Dark)
            .collect(),
    })
}

impl LibraryHost {
    /// Opens the pairing window for Connect a device, replacing any earlier
    /// secret, and returns the invite. Only while the host runs.
    pub async fn open_pairing(&self) -> Result<PairingInviteInfo, HostError> {
        // The identity first: `start` takes it while holding `running`.
        let pin = self.identity().await?.spki_sha256();
        // Held until the window is open, so a stop can't drain the server
        // (closing the window) between this check and the open, which would
        // leave a live secret on a stopped host.
        let running = self.running.lock().await;
        let status = match running.as_ref() {
            Some(current) => super::running_status(current),
            None => return Err(HostError::NotRunning),
        };
        // Checked before opening, so a host without addresses opens nothing.
        invite_hosts(&status)?;
        let opened = self.window.open().map_err(|e| HostError::Other {
            message: e.to_string(),
        })?;
        let local_name = self.config.local_name.clone();
        let invite = match build_invite(&status, pin, local_name, opened.secret) {
            Ok(invite) => invite,
            Err(e) => {
                self.window.close();
                return Err(e);
            }
        };
        let uri = invite.to_uri();
        let qr = match qr_matrix(&uri) {
            Ok(qr) => qr,
            Err(e) => {
                self.window.close();
                return Err(e);
            }
        };
        drop(running);
        notice_expiry(Arc::clone(&self.window), opened.expires_at);
        Ok(PairingInviteInfo {
            generation: opened.generation,
            uri,
            qr,
            expires_in_ms: opened
                .expires_at
                .saturating_duration_since(Instant::now())
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX),
        })
    }

    /// Closes the window the dialog opened as `generation`. A later opening
    /// is left alone. `false` if there was nothing of that generation to
    /// close.
    pub fn close_pairing(&self, generation: u64) -> bool {
        self.window.close_if(generation)
    }
}

/// Has the window notice its expiry on time, so the dialog hears of it.
fn notice_expiry(window: Arc<PairingWindow>, at: Instant) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep_until(at).await;
        window.status();
    });
}

/// Sends every change of `window` to `emit`, for as long as the window
/// lives.
pub fn forward_window_events(
    window: &PairingWindow,
    emit: impl Fn(PairingWindowEvent) + Send + 'static,
) {
    let mut changes = window.subscribe();
    tauri::async_runtime::spawn(async move {
        while changes.changed().await.is_ok() {
            let state = changes.borrow_and_update().clone();
            emit(state.into());
        }
    });
}

/// A device asks to pair, or the question is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PairingRequestEvent {
    /// Show "Pair <name>?". Answer with [`ConfirmBridge::answer`] and `id`.
    /// The name comes from the device: show it as plain text.
    Ask {
        id: u64,
        name: String,
        /// The check code the device shows too: 4 digits.
        code: String,
        /// The paired device this one replaces (the same install paired
        /// before), by name: plain text, like `name`.
        replaces: Option<String>,
        /// How long the host waits for the answer, for the prompt's
        /// countdown. The host's timer decides; this only shows it.
        #[serde(rename = "expiresInMs")]
        expires_in_ms: u64,
    },
    /// The device stopped waiting (it went away, or time ran out): hide the
    /// prompt with this `id`.
    Dismiss { id: u64 },
}

/// The host's [`PairingConfirm`]: asks the app, and routes its answer back
/// by a per-request id. Clones share one bridge.
#[derive(Clone)]
pub struct ConfirmBridge {
    inner: Arc<BridgeInner>,
}

struct BridgeInner {
    next_id: AtomicU64,
    /// The one question waiting. The window lets one device confirm at a
    /// time.
    pending: Mutex<Option<Pending>>,
    /// The host's confirm timeout, sent with each question.
    confirm_timeout: Duration,
    emit: Box<dyn Fn(PairingRequestEvent) + Send + Sync>,
}

struct Pending {
    id: u64,
    answer: oneshot::Sender<bool>,
}

impl ConfirmBridge {
    /// `confirm_timeout` is how long the host waits for an answer; it is
    /// only passed on to the prompt.
    pub fn new(
        confirm_timeout: Duration,
        emit: impl Fn(PairingRequestEvent) + Send + Sync + 'static,
    ) -> Self {
        ConfirmBridge {
            inner: Arc::new(BridgeInner {
                next_id: AtomicU64::new(1),
                pending: Mutex::new(None),
                confirm_timeout,
                emit: Box::new(emit),
            }),
        }
    }

    /// The user's answer to the question `id`. `false`, and nothing
    /// happens, for an id that isn't the one waiting: answered already,
    /// dismissed, or never asked.
    pub fn answer(&self, id: u64, approved: bool) -> bool {
        let mut pending = self.inner.pending();
        match pending.take() {
            Some(waiting) if waiting.id == id => waiting.answer.send(approved).is_ok(),
            other => {
                *pending = other;
                false
            }
        }
    }
}

impl BridgeInner {
    fn pending(&self) -> std::sync::MutexGuard<'_, Option<Pending>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl PairingConfirm for ConfirmBridge {
    fn confirm<'a>(
        &'a self,
        device_name: &'a str,
        check_code: &'a str,
        replaces: Option<&'a str>,
    ) -> ConfirmFuture<'a> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        let replaced = self.inner.pending().replace(Pending { id, answer });
        if let Some(old) = replaced {
            // Can't happen while the window confirms one device at a time;
            // if it did, the old question loses (its future sees a decline).
            (self.inner.emit)(PairingRequestEvent::Dismiss { id: old.id });
        }
        (self.inner.emit)(PairingRequestEvent::Ask {
            id,
            name: device_name.to_owned(),
            code: check_code.to_owned(),
            replaces: replaces.map(str::to_owned),
            expires_in_ms: u64::try_from(self.inner.confirm_timeout.as_millis())
                .unwrap_or(u64::MAX),
        });
        let guard = DismissOnDrop {
            inner: Arc::clone(&self.inner),
            id,
        };
        Box::pin(async move {
            let _guard = guard;
            answered.await.unwrap_or(false)
        })
    }
}

/// Dismisses the prompt when the confirm future goes away unanswered: the
/// host timed out or the device disconnected.
struct DismissOnDrop {
    inner: Arc<BridgeInner>,
    id: u64,
}

impl Drop for DismissOnDrop {
    fn drop(&mut self) {
        let mut pending = self.inner.pending();
        if pending.as_ref().is_some_and(|p| p.id == self.id) {
            pending.take();
            drop(pending);
            (self.inner.emit)(PairingRequestEvent::Dismiss { id: self.id });
        }
    }
}

#[cfg(test)]
mod tests;
