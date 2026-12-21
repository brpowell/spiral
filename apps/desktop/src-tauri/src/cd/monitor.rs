use crate::cd::events::{self, MonitorWake};
use crate::cd::platform;
use crate::cd::platform::session::burning_drives;
use crate::cd::types::CdDrive;
use std::collections::HashMap;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

const CD_DISC_CHANGED_EVENT: &str = "cd-disc-changed";
/// Let the UI finish loading before the first background refresh.
const INITIAL_POLL_DELAY: Duration = Duration::from_secs(3);
/// Base loop tick — cheap drive list only unless a probe is due or an event fired.
const TICK_INTERVAL: Duration = Duration::from_secs(15);
/// Fallback presence probe interval when volume events are unavailable or missed.
const FALLBACK_PRESENCE_PROBE_INTERVAL: Duration = Duration::from_secs(60);
/// Coalesce rapid mount/unmount notifications before refreshing drive state.
const EVENT_DEBOUNCE: Duration = Duration::from_millis(400);

static MONITOR_WAKE_TX: LazyLock<Mutex<Option<std::sync::mpsc::Sender<MonitorWake>>>> =
    LazyLock::new(|| Mutex::new(None));

struct MonitorState {
    last_drive_list_sig: String,
    last_emitted_sig: String,
    last_presence_probe: Instant,
    known_has_disc: HashMap<String, bool>,
    disc_revision: u64,
}

impl MonitorState {
    fn new() -> Self {
        Self {
            last_drive_list_sig: String::new(),
            last_emitted_sig: String::new(),
            last_presence_probe: Instant::now() - FALLBACK_PRESENCE_PROBE_INTERVAL,
            known_has_disc: HashMap::new(),
            disc_revision: 0,
        }
    }
}

fn drive_list_signature(drives: &[CdDrive]) -> String {
    drives
        .iter()
        .map(|drive| format!("{}:{}", drive.id, drive.name))
        .collect::<Vec<_>>()
        .join("|")
}

fn full_signature(drives: &[CdDrive], disc_revision: u64) -> String {
    let drives_sig = drives
        .iter()
        .map(|drive| format!("{}:{}:{}", drive.id, drive.name, drive.has_disc))
        .collect::<Vec<_>>()
        .join("|");
    format!("r{disc_revision}|{drives_sig}")
}

fn apply_presence_probes(drives: &mut [CdDrive], state: &mut MonitorState) {
    let previous = state.known_has_disc.clone();
    for drive in drives.iter_mut() {
        if platform::should_skip_monitor_probe(&drive.id) {
            drive.has_disc = platform::cached_disc_presence(&drive.id)
                .or_else(|| state.known_has_disc.get(&drive.id).copied())
                .unwrap_or(drive.has_disc);
            continue;
        }

        match platform::probe_disc_presence_try(&drive.id) {
            Some(Ok(has_disc)) => drive.has_disc = has_disc,
            Some(Err(err)) => {
                eprintln!("cd monitor: probe {} failed: {err}", drive.id);
                drive.has_disc = platform::cached_disc_presence(&drive.id)
                    .or_else(|| state.known_has_disc.get(&drive.id).copied())
                    .unwrap_or(false);
            }
            None => {
                drive.has_disc = platform::cached_disc_presence(&drive.id)
                    .or_else(|| state.known_has_disc.get(&drive.id).copied())
                    .unwrap_or(false);
            }
        }
    }

    state.known_has_disc = drives
        .iter()
        .map(|drive| (drive.id.clone(), drive.has_disc))
        .collect();

    if drives.iter().any(|drive| {
        previous
            .get(&drive.id)
            .is_none_or(|was| *was != drive.has_disc)
    }) {
        state.disc_revision = state.disc_revision.saturating_add(1);
    }

    state.last_presence_probe = Instant::now();
}

fn apply_wake(wake: &MonitorWake, state: &mut MonitorState) {
    let mut bump_if_optical = |path: &str| {
        if platform::is_optical_disc_volume(path) {
            state.disc_revision = state.disc_revision.saturating_add(1);
        }
    };

    match wake {
        MonitorWake::VolumeMounted { path } => {
            platform::note_volume_mounted(path);
            bump_if_optical(path);
        }
        MonitorWake::VolumeUnmounted { path } => {
            // Bump even when diskutil can't classify a yanked volume path.
            let cleared = platform::note_volume_unmounted(path);
            if cleared || platform::is_optical_disc_volume(path) {
                state.disc_revision = state.disc_revision.saturating_add(1);
            }
        }
        // The burn itself makes the drive come and go. The writer wakes us when it is done.
        MonitorWake::DeviceStatusChanged if !burning_drives().is_empty() => {}
        MonitorWake::DeviceStatusChanged => {
            platform::note_device_status_changed();
            state.disc_revision = state.disc_revision.saturating_add(1);
        }
    }
}

fn drain_and_apply_wakes(
    rx: &std::sync::mpsc::Receiver<MonitorWake>,
    first: MonitorWake,
    state: &Arc<Mutex<MonitorState>>,
) {
    let mut guard = state.lock().expect("cd monitor state poisoned");
    apply_wake(&first, &mut guard);
    while let Ok(wake) = rx.try_recv() {
        apply_wake(&wake, &mut guard);
    }
}

fn refresh_drives(
    state: &Arc<Mutex<MonitorState>>,
    force_presence_probe: bool,
) -> Option<Vec<CdDrive>> {
    // Always enumerate so a USB yank can clear busy sessions; skip deep probes
    // only while a remaining drive is still busy.
    let mut drives = match platform::list_drives_try()? {
        Ok(drives) => drives,
        Err(err) => {
            eprintln!("cd monitor: list_drives failed: {err}");
            return None;
        }
    };

    if platform::prune_missing_drive_sessions(&drives) {
        let mut guard = state.lock().expect("cd monitor state poisoned");
        guard.disc_revision = guard.disc_revision.saturating_add(1);
    }

    let busy = platform::is_drive_busy();

    let mut guard = state.lock().expect("cd monitor state poisoned");
    let list_sig = drive_list_signature(&drives);
    let list_changed = guard.last_drive_list_sig != list_sig;
    if list_changed {
        guard.last_drive_list_sig = list_sig;
    }

    let fallback_due = guard.last_presence_probe.elapsed() >= FALLBACK_PRESENCE_PROBE_INTERVAL;
    let should_probe_presence = !busy && (force_presence_probe || list_changed || fallback_due);

    if should_probe_presence {
        apply_presence_probes(&mut drives, &mut guard);
    } else {
        for drive in &mut drives {
            drive.has_disc = platform::cached_disc_presence(&drive.id)
                .or_else(|| guard.known_has_disc.get(&drive.id).copied())
                .unwrap_or(false);
        }
        if list_changed {
            guard.known_has_disc = drives
                .iter()
                .map(|drive| (drive.id.clone(), drive.has_disc))
                .collect();
            guard.disc_revision = guard.disc_revision.saturating_add(1);
        }
    }

    Some(drives)
}

fn emit_if_changed(app: &AppHandle, state: &Arc<Mutex<MonitorState>>, drives: Vec<CdDrive>) {
    let signature = {
        let guard = state.lock().expect("cd monitor state poisoned");
        full_signature(&drives, guard.disc_revision)
    };
    let changed = {
        let mut guard = state.lock().expect("cd monitor state poisoned");
        let changed = guard.last_emitted_sig != signature;
        if changed {
            guard.last_emitted_sig = signature;
        }
        changed
    };

    if changed {
        let payload = CdDiscChangedPayload { drives };
        if let Err(err) = app.emit(CD_DISC_CHANGED_EVENT, payload) {
            eprintln!("cd monitor: emit failed: {err}");
        }
    }
}

/// Look at the drives again soon, because something we did changed a disc.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn wake() {
    let tx = MONITOR_WAKE_TX.lock().expect("monitor wake tx poisoned");
    if let Some(tx) = tx.as_ref() {
        let _ = tx.send(MonitorWake::DeviceStatusChanged);
    }
}

pub fn start_monitor(app: AppHandle) {
    let (tx, rx) = std::sync::mpsc::channel();
    *MONITOR_WAKE_TX.lock().expect("monitor wake tx poisoned") = Some(tx.clone());

    if let Err(err) = events::start_volume_events(tx) {
        eprintln!("cd monitor: volume events failed: {err}");
    }

    let state = Arc::new(Mutex::new(MonitorState::new()));

    thread::spawn(move || {
        thread::sleep(INITIAL_POLL_DELAY);

        loop {
            let force_presence_probe = match rx.recv_timeout(TICK_INTERVAL) {
                Ok(wake) => {
                    thread::sleep(EVENT_DEBOUNCE);
                    drain_and_apply_wakes(&rx, wake, &state);
                    true
                }
                Err(RecvTimeoutError::Timeout) => false,
                Err(RecvTimeoutError::Disconnected) => false,
            };

            if let Some(drives) = refresh_drives(&state, force_presence_probe) {
                emit_if_changed(&app, &state, drives);
            }
        }
    });
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CdDiscChangedPayload {
    drives: Vec<CdDrive>,
}
