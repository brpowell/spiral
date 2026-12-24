//! Per-drive session state: operation phase, detail-view pin, and presence cache.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::cd::types::CdDrive;

pub const STATUS_CACHE_TTL: Duration = Duration::from_secs(4);
pub const PRESENCE_CACHE_TTL: Duration = Duration::from_secs(8);

/// What the app is doing with a drive. Drives monitor/mutual-exclusion behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveSessionPhase {
    Idle,
    ReadingMetadata,
    Playing,
    Ejecting,
    Ripping,
    /// The CD writer owns the drive. Nothing else may touch it, or take the phase over.
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
        allow(dead_code)
    )]
    Burning,
}

impl DriveSessionPhase {
    fn blocks_monitor(self) -> bool {
        !matches!(self, DriveSessionPhase::Idle)
    }
}

#[derive(Debug)]
struct CachedDriveStatus {
    has_audio_cd: Option<bool>,
    volume_path: Option<String>,
    had_successful_read: bool,
    updated_at: Instant,
}

impl CachedDriveStatus {
    fn new_stale() -> Self {
        Self {
            has_audio_cd: None,
            volume_path: None,
            had_successful_read: false,
            updated_at: Instant::now() - STATUS_CACHE_TTL * 2,
        }
    }
}

#[derive(Debug)]
struct DriveSession {
    phase: DriveSessionPhase,
    /// Concurrent `Playing` guards (dual CD sessions for gapless preload).
    playing_refcount: u32,
    detail_view_open: bool,
    /// Display name while burning, for when the system stops listing the drive.
    burning_name: Option<String>,
    cache: CachedDriveStatus,
}

impl DriveSession {
    fn new() -> Self {
        Self {
            phase: DriveSessionPhase::Idle,
            playing_refcount: 0,
            detail_view_open: false,
            burning_name: None,
            cache: CachedDriveStatus::new_stale(),
        }
    }
}

struct DriveSessionStore {
    drives: HashMap<String, DriveSession>,
}

impl DriveSessionStore {
    fn entry_mut(&mut self, drive_id: &str) -> &mut DriveSession {
        self.drives
            .entry(drive_id.to_string())
            .or_insert_with(DriveSession::new)
    }
}

static SESSIONS: LazyLock<Mutex<DriveSessionStore>> = LazyLock::new(|| {
    Mutex::new(DriveSessionStore {
        drives: HashMap::new(),
    })
});

fn with_sessions<R>(f: impl FnOnce(&mut DriveSessionStore) -> R) -> R {
    let mut guard = SESSIONS.lock().expect("drive sessions poisoned");
    f(&mut guard)
}

/// True while any drive has a user-facing read or eject in progress.
pub fn is_any_drive_busy() -> bool {
    with_sessions(|store| {
        store
            .drives
            .values()
            .any(|session| session.phase.blocks_monitor())
    })
}

pub fn set_detail_view_drive(drive_id: Option<&str>) {
    with_sessions(|store| {
        for session in store.drives.values_mut() {
            session.detail_view_open = false;
        }
        if let Some(id) = drive_id {
            store.entry_mut(id).detail_view_open = true;
        }
    });
}

pub fn should_skip_monitor_probe(drive_id: &str) -> bool {
    with_sessions(|store| {
        let Some(session) = store.drives.get(drive_id) else {
            return false;
        };
        session.detail_view_open
            && cached_has_audio_cd(&session.cache, PRESENCE_CACHE_TTL) == Some(true)
    })
}

pub fn cached_disc_presence(drive_id: &str) -> Option<bool> {
    with_sessions(|store| {
        store
            .drives
            .get(drive_id)
            .and_then(|session| match session.phase {
                DriveSessionPhase::Burning => Some(true),
                _ => cached_has_audio_cd(&session.cache, PRESENCE_CACHE_TTL),
            })
    })
}

fn cached_has_audio_cd(cache: &CachedDriveStatus, ttl: Duration) -> Option<bool> {
    if cache.updated_at.elapsed() <= ttl {
        cache.has_audio_cd
    } else {
        None
    }
}

fn with_status_cache<R>(drive_id: &str, f: impl FnOnce(&mut CachedDriveStatus) -> R) -> R {
    with_sessions(|store| {
        let session = store.entry_mut(drive_id);
        f(&mut session.cache)
    })
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn cached_volume_path(drive_id: &str) -> Option<String> {
    with_status_cache(drive_id, |cache| {
        if cache.updated_at.elapsed() <= STATUS_CACHE_TTL {
            cache.volume_path.clone()
        } else {
            None
        }
    })
}

pub fn update_status_cache(
    drive_id: &str,
    has_audio_cd: Option<bool>,
    volume_path: Option<String>,
) {
    with_status_cache(drive_id, |cache| {
        if let Some(has_disc) = has_audio_cd {
            cache.has_audio_cd = Some(has_disc);
        }
        if volume_path.is_some() {
            cache.volume_path = volume_path;
        }
        cache.updated_at = Instant::now();
    });
}

pub fn mark_drive_read_success(drive_id: &str) {
    with_status_cache(drive_id, |cache| {
        cache.had_successful_read = true;
        cache.updated_at = Instant::now();
    });
}

pub fn drive_had_successful_read(drive_id: &str) -> bool {
    with_status_cache(drive_id, |cache| cache.had_successful_read)
}

pub fn cached_has_audio_cd_for_drive(drive_id: &str, ttl: Duration) -> Option<bool> {
    with_sessions(|store| {
        store
            .drives
            .get(drive_id)
            .and_then(|session| cached_has_audio_cd(&session.cache, ttl))
    })
}

pub fn is_read_in_progress(drive_id: &str) -> bool {
    with_sessions(|store| {
        store
            .drives
            .get(drive_id)
            .is_some_and(|session| session.phase == DriveSessionPhase::ReadingMetadata)
    })
}

pub fn is_playing(drive_id: &str) -> bool {
    with_sessions(|store| {
        store
            .drives
            .get(drive_id)
            .is_some_and(|session| session.phase == DriveSessionPhase::Playing)
    })
}

pub fn is_ripping(drive_id: &str) -> bool {
    with_sessions(|store| {
        store
            .drives
            .get(drive_id)
            .is_some_and(|session| session.phase == DriveSessionPhase::Ripping)
    })
}

#[cfg_attr(
    not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
    allow(dead_code)
)]
pub fn is_burning(drive_id: &str) -> bool {
    with_sessions(|store| {
        store
            .drives
            .get(drive_id)
            .is_some_and(|session| session.phase == DriveSessionPhase::Burning)
    })
}

/// Drives that are burning right now. The system may not list them: on macOS a drive loses its
/// device name while the writer owns it.
pub fn burning_drives() -> Vec<CdDrive> {
    with_sessions(|store| {
        store
            .drives
            .iter()
            .filter(|(_, session)| session.phase == DriveSessionPhase::Burning)
            .map(|(id, session)| CdDrive {
                id: id.clone(),
                name: session.burning_name.clone().unwrap_or_else(|| id.clone()),
                has_disc: true,
            })
            .collect()
    })
}

/// User-initiated TOC / CD-Text reads must not contend with playback or ripping.
pub fn should_defer_user_disc_read(drive_id: &str) -> bool {
    is_playing(drive_id) || is_ripping(drive_id)
}

pub fn invalidate_presence_cache(drive_id: &str) {
    with_status_cache(drive_id, |cache| {
        cache.has_audio_cd = None;
        cache.volume_path = None;
        cache.updated_at = Instant::now() - STATUS_CACHE_TTL * 2;
    });
}

pub fn invalidate_all_presence_cache() {
    with_sessions(|store| {
        for session in store.drives.values_mut() {
            session.cache.has_audio_cd = None;
            session.cache.volume_path = None;
            session.cache.updated_at = Instant::now() - STATUS_CACHE_TTL * 2;
        }
    });
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn normalize_volume_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.trim_end_matches('/').to_string()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn clear_drive_on_unmount(normalized_volume_path: &str, bsd_name: Option<&str>) -> bool {
    if normalized_volume_path.is_empty() {
        return false;
    }

    with_sessions(|store| {
        let mut cleared = false;
        for (drive_id, session) in store.drives.iter_mut() {
            let matches_volume = session
                .cache
                .volume_path
                .as_ref()
                .is_some_and(|cached_path| {
                    normalize_volume_path(cached_path) == normalized_volume_path
                });
            let matches_bsd = bsd_name.is_some_and(|bsd| bsd == drive_id.as_str());
            if !matches_volume && !matches_bsd {
                continue;
            }
            session.cache.has_audio_cd = Some(false);
            session.cache.volume_path = None;
            session.cache.updated_at = Instant::now();
            cleared = true;
        }
        cleared
    })
}

pub fn remove_drive(drive_id: &str) {
    with_sessions(|store| {
        store.drives.remove(drive_id);
    });
}

/// Drop sessions for drives that no longer enumerate (USB yank while playing/busy).
/// Returns true when any session was removed.
pub fn prune_missing_drives(present_ids: &[String]) -> bool {
    with_sessions(|store| {
        let before = store.drives.len();
        store.drives.retain(|id, session| {
            session.phase == DriveSessionPhase::Burning
                || present_ids.iter().any(|present| present == id)
        });
        store.drives.len() != before
    })
}

/// True when any drive session still thinks an audio CD is present within TTL.
#[cfg(target_os = "macos")]
pub fn any_cached_disc_present() -> bool {
    with_sessions(|store| {
        store
            .drives
            .values()
            .any(|session| cached_has_audio_cd(&session.cache, PRESENCE_CACHE_TTL) == Some(true))
    })
}

pub struct DriveSessionGuard {
    drive_id: String,
    phase: DriveSessionPhase,
}

impl Drop for DriveSessionGuard {
    fn drop(&mut self) {
        with_sessions(|store| {
            if let Some(session) = store.drives.get_mut(&self.drive_id) {
                if self.phase == DriveSessionPhase::Playing {
                    session.playing_refcount = session.playing_refcount.saturating_sub(1);
                    if session.playing_refcount == 0 && session.phase == DriveSessionPhase::Playing
                    {
                        session.phase = DriveSessionPhase::Idle;
                    }
                    return;
                }
                if session.phase == self.phase {
                    session.phase = DriveSessionPhase::Idle;
                }
            }
        });
    }
}

/// Marks what the app does with the drive until the guard is dropped. Fails while the drive is
/// burning a disc.
pub fn begin_phase(drive_id: &str, phase: DriveSessionPhase) -> Result<DriveSessionGuard, String> {
    with_sessions(|store| {
        let session = store.entry_mut(drive_id);
        if session.phase == DriveSessionPhase::Burning {
            return Err("The drive is busy burning a disc".to_string());
        }
        if phase == DriveSessionPhase::Playing {
            session.playing_refcount = session.playing_refcount.saturating_add(1);
        }
        session.phase = phase;
        Ok(DriveSessionGuard {
            drive_id: drive_id.to_string(),
            phase,
        })
    })
}

/// Reserves the drive for a burn, or says what it is doing instead. `name` is what lists call it
/// until the guard is dropped.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
    allow(dead_code)
)]
pub fn begin_burning(drive_id: &str, name: &str) -> Result<DriveSessionGuard, DriveSessionPhase> {
    with_sessions(|store| {
        let session = store.entry_mut(drive_id);
        if session.phase != DriveSessionPhase::Idle {
            return Err(session.phase);
        }
        session.phase = DriveSessionPhase::Burning;
        session.burning_name = Some(name.to_string());
        Ok(DriveSessionGuard {
            drive_id: drive_id.to_string(),
            phase: DriveSessionPhase::Burning,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_refcount_keeps_phase_until_last_guard_drops() {
        let drive = "test-drive-refcount";
        remove_drive(drive);

        let first = begin_phase(drive, DriveSessionPhase::Playing).unwrap();
        let second = begin_phase(drive, DriveSessionPhase::Playing).unwrap();
        assert!(is_playing(drive));

        drop(first);
        assert!(
            is_playing(drive),
            "phase should stay Playing while a second guard is live"
        );

        drop(second);
        assert!(!is_playing(drive));
        remove_drive(drive);
    }

    #[test]
    fn nothing_takes_a_burning_drive_over() {
        let drive = "test-drive-burning";
        remove_drive(drive);

        let burn = begin_burning(drive, "Test Burner").unwrap();
        for phase in [
            DriveSessionPhase::ReadingMetadata,
            DriveSessionPhase::Playing,
            DriveSessionPhase::Ejecting,
            DriveSessionPhase::Ripping,
        ] {
            assert!(begin_phase(drive, phase).is_err(), "{phase:?}");
        }
        assert!(is_burning(drive));
        assert_eq!(cached_disc_presence(drive), Some(true));
        assert_eq!(
            begin_burning(drive, "Test Burner").err(),
            Some(DriveSessionPhase::Burning)
        );

        drop(burn);
        assert!(!is_burning(drive));
        assert!(begin_phase(drive, DriveSessionPhase::Playing).is_ok());
        remove_drive(drive);
    }

    #[test]
    fn a_burn_waits_for_the_drive_to_be_idle() {
        let drive = "test-drive-ripping";
        remove_drive(drive);

        let rip = begin_phase(drive, DriveSessionPhase::Ripping).unwrap();
        assert_eq!(
            begin_burning(drive, "Test Burner").err(),
            Some(DriveSessionPhase::Ripping)
        );
        drop(rip);
        assert!(begin_burning(drive, "Test Burner").is_ok());
        remove_drive(drive);
    }

    #[test]
    fn a_burning_drive_survives_not_being_listed() {
        let drive = "test-drive-unlisted";
        remove_drive(drive);

        let burn = begin_burning(drive, "Test Burner").unwrap();
        let present: Vec<String> = with_sessions(|store| {
            store
                .drives
                .keys()
                .filter(|id| *id != drive)
                .cloned()
                .collect()
        });
        prune_missing_drives(&present);
        let listed = burning_drives().into_iter().find(|d| d.id == drive);
        assert_eq!(listed.map(|d| d.name).as_deref(), Some("Test Burner"));

        drop(burn);
        assert!(!burning_drives().iter().any(|d| d.id == drive));
        remove_drive(drive);
    }
}
