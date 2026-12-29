//! What the job asks of the outside world. Real drives on one side, the fake one on the other.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::cd::burn::drive::{query_drive, ClaimedDrive, Whereabouts};
use crate::cd::burn::writer::capabilities::DriveReport;
use crate::cd::burn::writer::error::BurnError;
use crate::cd::burn::writer::events::BurnEvent;
use crate::cd::burn::writer::{self, BurnOptions, BurnOutcome, BurnPlan};
use crate::cd::platform;
use crate::cd::platform::session::{begin_phase, DriveSessionPhase};
use crate::cd::playback::damage::{run_budgeted, RipBudget};
use crate::cd::playback::read_track_pcm;
use crate::cd::types::{CdDisc, CdDiscCdText, CdDrive};

/// How a burn ended, and what the drive is called now that it is back in the system's hands.
pub struct Burned {
    pub result: Result<BurnOutcome, BurnError>,
    /// `None` when there is no disc in the drive anymore, or it can't be seen yet.
    pub drive_id: Option<String>,
}

pub trait Burner {
    /// What the drive is called on screen.
    fn drive_name(&mut self, drive_id: &str) -> Option<String>;

    /// What the drive and its disc can do. Leaves the drive to everyone else.
    fn check(&mut self, drive_id: &str) -> Result<DriveReport, BurnError>;

    /// Takes the drive over, burns, and gives it back.
    fn burn(
        &mut self,
        drive_id: &str,
        plan: &BurnPlan,
        options: &BurnOptions,
        cancel: &AtomicBool,
        events: &mut dyn FnMut(BurnEvent),
    ) -> Burned;

    /// Waits for a disc in the drive that was called `drive_id`, or is called `name`.
    fn find_disc(
        &mut self,
        drive_id: &str,
        name: &str,
        limit: Duration,
        cancel: &AtomicBool,
    ) -> Option<String>;

    /// The track list, once the disc can be read.
    fn read_disc(&mut self, drive_id: &str) -> Result<Option<CdDisc>, String>;

    fn read_text(&mut self, drive_id: &str) -> Result<Option<CdDiscCdText>, String>;

    fn read_track(&mut self, drive_id: &str, number: u32) -> Result<Vec<i16>, String>;

    /// Before another attempt at something that may just need a moment.
    fn pause(&mut self, time: Duration);
}

/// A drive of this computer, through [`drive`](crate::cd::burn::drive) and the code that reads
/// discs for the rest of the app.
#[derive(Default)]
pub struct SystemBurner {
    /// The drive we burned in last, where its id can change. Two of the same model share a name.
    #[cfg(target_os = "macos")]
    hardware_id: Option<u64>,
}

impl SystemBurner {
    #[cfg(target_os = "macos")]
    fn whereabouts(&self) -> Whereabouts {
        self.hardware_id
            .map_or(Whereabouts::Unknown, crate::cd::burn::drive::locate)
    }

    #[cfg(not(target_os = "macos"))]
    fn whereabouts(&self) -> Whereabouts {
        Whereabouts::Unknown
    }
}

/// The drives that can be the one that was called `drive_id`, likeliest first.
fn candidates(
    mut drives: Vec<CdDrive>,
    drive_id: &str,
    name: &str,
    whereabouts: &Whereabouts,
) -> Vec<CdDrive> {
    match whereabouts {
        Whereabouts::Named(id) => drives.retain(|drive| drive.id == *id),
        Whereabouts::Empty => drives.clear(),
        Whereabouts::Unknown => {
            drives.retain(|drive| drive.id == drive_id || drive.name == name);
            // The same id first: two drives can share a name.
            drives.sort_by_key(|drive| drive.id != drive_id);
        }
    }
    drives
}

impl Burner for SystemBurner {
    fn drive_name(&mut self, drive_id: &str) -> Option<String> {
        platform::list_drives()
            .ok()?
            .into_iter()
            .find(|drive| drive.id == drive_id)
            .map(|drive| drive.name)
    }

    fn check(&mut self, drive_id: &str) -> Result<DriveReport, BurnError> {
        query_drive(drive_id)
    }

    fn burn(
        &mut self,
        drive_id: &str,
        plan: &BurnPlan,
        options: &BurnOptions,
        cancel: &AtomicBool,
        events: &mut dyn FnMut(BurnEvent),
    ) -> Burned {
        // While it still goes by its id.
        #[cfg(target_os = "macos")]
        {
            self.hardware_id = crate::cd::burn::drive::hardware_id(drive_id);
        }
        let mut drive = match ClaimedDrive::claim(drive_id) {
            Ok(drive) => drive,
            Err(err) => {
                return Burned {
                    result: Err(err),
                    drive_id: Some(drive_id.to_string()),
                }
            }
        };
        let result = writer::burn(&mut drive, plan, options, cancel, events);
        Burned {
            result,
            drive_id: drive.release(),
        }
    }

    fn find_disc(
        &mut self,
        drive_id: &str,
        name: &str,
        limit: Duration,
        cancel: &AtomicBool,
    ) -> Option<String> {
        let start = Instant::now();
        loop {
            let drives = platform::list_drives().unwrap_or_default();
            platform::note_device_status_changed();
            let found = candidates(drives, drive_id, name, &self.whereabouts())
                .into_iter()
                .find(|drive| platform::probe_disc_presence(&drive.id) == Ok(true));
            if let Some(drive) = found {
                return Some(drive.id);
            }
            if start.elapsed() > limit || cancel.load(Ordering::Relaxed) {
                return None;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }

    fn read_disc(&mut self, drive_id: &str) -> Result<Option<CdDisc>, String> {
        platform::get_disc_info(drive_id)
    }

    fn read_text(&mut self, drive_id: &str) -> Result<Option<CdDiscCdText>, String> {
        platform::get_disc_cdtext(drive_id)
    }

    fn read_track(&mut self, drive_id: &str, number: u32) -> Result<Vec<i16>, String> {
        let _guard = begin_phase(drive_id, DriveSessionPhase::Ripping)?;
        let drive = drive_id.to_string();
        let pcm = run_budgeted(Arc::new(RipBudget::new()), move |budget| {
            read_track_pcm(&drive, number, budget)
        })?;
        Ok(pcm.samples)
    }

    fn pause(&mut self, time: Duration) {
        thread::sleep(time);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_drive_of_the_same_model_is_never_taken_for_ours() {
        let drive = |id: &str| CdDrive {
            id: id.to_string(),
            name: "Burner".to_string(),
            has_disc: true,
        };
        let found = |ids: &[&str], whereabouts| -> Vec<String> {
            let drives = ids.iter().map(|id| drive(id)).collect();
            candidates(drives, "disk4", "Burner", &whereabouts)
                .into_iter()
                .map(|drive| drive.id)
                .collect()
        };
        // Ours pushed its disc out, and only the other one is listed.
        assert!(found(&["disk5"], Whereabouts::Empty).is_empty());
        let named = |id: &str| Whereabouts::Named(id.to_string());
        assert_eq!(found(&["disk5", "disk6"], named("disk6")), ["disk6"]);
        // The other one may even have got our old id.
        assert_eq!(found(&["disk4", "disk6"], named("disk6")), ["disk6"]);
        assert_eq!(
            found(&["disk5", "disk4"], Whereabouts::Unknown),
            ["disk4", "disk5"]
        );
    }
}
