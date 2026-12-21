//! The Mac's drives plus the simulated one, in developer builds with the `fake-cd-drive` feature.

use super::macos;
use crate::cd::burn::job::simulated::{self, DRIVE_ID};
use crate::cd::types::{CdDisc, CdDiscCdText, CdDrive};

pub fn list_drives() -> Result<Vec<CdDrive>, String> {
    let mut drives = macos::list_drives()?;
    drives.extend(simulated::drive());
    Ok(drives)
}

pub fn list_drives_try() -> Option<Result<Vec<CdDrive>, String>> {
    let drives = macos::list_drives_try()?.map(|mut drives| {
        drives.extend(simulated::drive());
        drives
    });
    Some(drives)
}

pub fn probe_disc_presence(drive_id: &str) -> Result<bool, String> {
    match drive_id {
        DRIVE_ID => Ok(simulated::has_disc()),
        _ => macos::probe_disc_presence(drive_id),
    }
}

pub fn probe_disc_presence_try(drive_id: &str) -> Option<Result<bool, String>> {
    match drive_id {
        DRIVE_ID => Some(Ok(simulated::has_disc())),
        _ => macos::probe_disc_presence_try(drive_id),
    }
}

pub fn get_disc_info(drive_id: &str) -> Result<Option<CdDisc>, String> {
    match drive_id {
        DRIVE_ID => simulated::disc(),
        _ => macos::get_disc_info(drive_id),
    }
}

pub fn get_disc_cdtext(drive_id: &str) -> Result<Option<CdDiscCdText>, String> {
    match drive_id {
        DRIVE_ID => simulated::text(),
        _ => macos::get_disc_cdtext(drive_id),
    }
}

pub fn eject_disc(drive_id: &str) -> Result<(), String> {
    match drive_id {
        DRIVE_ID => {
            simulated::eject();
            Ok(())
        }
        _ => macos::eject_disc(drive_id),
    }
}
