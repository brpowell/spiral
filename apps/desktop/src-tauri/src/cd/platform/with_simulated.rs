//! The computer's drives plus the simulated one, in debug builds.

#[cfg(target_os = "linux")]
use super::linux as system;
#[cfg(target_os = "macos")]
use super::macos as system;
#[cfg(target_os = "windows")]
use super::windows as system;
use crate::cd::burn::job::simulated::{self, DRIVE_ID};
use crate::cd::types::{CdDisc, CdDiscCdText, CdDrive};

pub fn list_drives() -> Result<Vec<CdDrive>, String> {
    let mut drives = system::list_drives()?;
    drives.extend(simulated::drive());
    Ok(drives)
}

pub fn list_drives_try() -> Option<Result<Vec<CdDrive>, String>> {
    let drives = system::list_drives_try()?.map(|mut drives| {
        drives.extend(simulated::drive());
        drives
    });
    Some(drives)
}

pub fn probe_disc_presence(drive_id: &str) -> Result<bool, String> {
    match drive_id {
        DRIVE_ID => Ok(simulated::has_disc()),
        _ => system::probe_disc_presence(drive_id),
    }
}

pub fn probe_disc_presence_try(drive_id: &str) -> Option<Result<bool, String>> {
    match drive_id {
        DRIVE_ID => Some(Ok(simulated::has_disc())),
        _ => system::probe_disc_presence_try(drive_id),
    }
}

pub fn get_disc_info(drive_id: &str) -> Result<Option<CdDisc>, String> {
    match drive_id {
        DRIVE_ID => simulated::disc(),
        _ => system::get_disc_info(drive_id),
    }
}

pub fn get_disc_cdtext(drive_id: &str) -> Result<Option<CdDiscCdText>, String> {
    match drive_id {
        DRIVE_ID => simulated::text(),
        _ => system::get_disc_cdtext(drive_id),
    }
}

pub fn eject_disc(drive_id: &str) -> Result<(), String> {
    match drive_id {
        DRIVE_ID => {
            simulated::eject();
            Ok(())
        }
        _ => system::eject_disc(drive_id),
    }
}
