//! What claiming a drive takes on every platform.

use std::thread;
use std::time::{Duration, Instant};

use crate::cd::burn::writer::error::{BurnError, BurnErrorCode, Position};
use crate::cd::burn::writer::events::BurnPhase;
use crate::cd::platform::session::{self, DriveSessionGuard, DriveSessionPhase};
use crate::cd::{platform, playback};

/// How long others get to let go of the drive.
pub const IDLE_WAIT: Duration = Duration::from_secs(5);

/// A failure from before the burn, with the disc untouched.
pub fn failure(code: BurnErrorCode, message: &str) -> BurnError {
    let before_the_burn = Position {
        phase: BurnPhase::Checking,
        sector: None,
        disc_spoiled: false,
    };
    BurnError::new(code, message, before_the_burn)
}

/// Stops playback from the drive and keeps the rest of Spiral off it.
pub fn reserve(drive_id: &str) -> Result<DriveSessionGuard, BurnError> {
    let name = platform::list_drives()
        .unwrap_or_default()
        .into_iter()
        .find(|drive| drive.id == drive_id)
        .map_or_else(|| drive_id.to_string(), |drive| drive.name);
    let start = Instant::now();
    loop {
        playback::stop_for_drive(drive_id);
        let phase = match session::begin_burning(drive_id, &name) {
            Ok(session) => return Ok(session),
            Err(phase) => phase,
        };
        let passing = matches!(
            phase,
            DriveSessionPhase::Playing | DriveSessionPhase::ReadingMetadata
        );
        if !passing || start.elapsed() > IDLE_WAIT {
            return Err(failure(
                BurnErrorCode::DriveInUse,
                "Spiral is still using the drive. Try again when it is done.",
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}
