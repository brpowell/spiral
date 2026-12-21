//! The disc writer: burns a prepared audio CD with standard MMC commands.
//!
//! Nothing here knows the platform. A [`DriveConnection`] carries commands to the drive, and
//! everything that happens is reported as [`BurnEvent`]s.
//!
//! A burn is session-at-once when the drive can: the cue sheet ([`cue_sheet`]) describes the
//! whole disc, then the CD-Text lead-in ([`lead_in`]) and the audio follow as one stream. See
//! [`mode`] for what happens on lesser drives. The disc is always finalized.

pub mod capabilities;
pub(super) mod clock;
pub(super) mod commands;
pub mod connection;
mod cue_sheet;
mod engine;
pub mod error;
pub mod events;
#[cfg(any(test, all(debug_assertions, feature = "fake-cd-drive")))]
// Only the tests use all of it.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) mod fake;
mod lead_in;
mod meter;
pub mod mode;
mod session;
mod source;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use serde::Serialize;

use crate::cd::burn::audio::layout::DiscLayout;
use crate::cd::gate::cd_burning_available;

use capabilities::DriveReport;
use clock::{Clock, SystemClock};
use connection::DriveConnection;
use error::{BurnError, BurnErrorCode};
use events::{BurnEvent, BurnPhase, Downgrade};
use mode::BurnMode;
use session::Session;

pub(super) use engine::{minutes, sectors_needed, track_at_once_ranges};

/// Everything that goes on the disc.
#[derive(Debug, Clone)]
pub struct BurnPlan {
    pub layout: DiscLayout,
    /// The PCM file the layout describes, starting with track 1's pregap.
    pub pcm_path: PathBuf,
    /// Encoded 18-byte packs; empty for a disc without CD-Text.
    pub cd_text_packs: Vec<u8>,
    /// UPC/EAN, 12 or 13 digits. An invalid one is left out, like invalid ISRCs.
    pub catalog_number: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BurnOptions {
    /// Units of 1000 bytes/s, one of [`DriveReport::write_speeds`]. `None` is the maximum.
    pub speed: Option<u16>,
    /// Run the whole burn with the laser off. Refused if the drive can't.
    pub test_burn: bool,
    /// Report every command as [`BurnEvent::Command`].
    pub trace: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnOutcome {
    pub mode: BurnMode,
    pub test_burn: bool,
    pub downgrades: Vec<Downgrade>,
    pub underrun_pauses: u32,
    /// The disc was pushed out because the drive took the test burn for a real one. It is still
    /// blank, and the drive sees that once the disc is put back in.
    pub ejected: bool,
}

/// Ask what the drive and the disc in it can do, without changing anything. Pass the report to
/// [`mode::choose_mode`] to know what a burn would drop.
pub fn check_drive(connection: &mut dyn DriveConnection) -> Result<DriveReport, BurnError> {
    let clock = SystemClock::new();
    let cancel = AtomicBool::new(false);
    let mut ignore = |_| {};
    let mut session = Session::new(connection, &clock, &mut ignore, &cancel, false);
    engine::check(&mut session)
}

/// Burn `plan`. Blocks until the disc is finished, the burn fails, or `cancel` is set. Failures
/// are both reported as an event and returned.
pub fn burn(
    connection: &mut dyn DriveConnection,
    plan: &BurnPlan,
    options: &BurnOptions,
    cancel: &AtomicBool,
    events: &mut dyn FnMut(BurnEvent),
) -> Result<BurnOutcome, BurnError> {
    if !cd_burning_available() {
        let clock = SystemClock::new();
        let mut session = Session::new(connection, &clock, events, cancel, false);
        let error = session.error(
            BurnErrorCode::Unavailable,
            "This version of Spiral can't burn CDs.",
        );
        session.emit(BurnEvent::Error(error.clone()));
        return Err(error);
    }
    burn_with_clock(
        connection,
        plan,
        options,
        cancel,
        events,
        &SystemClock::new(),
    )
}

pub(super) fn burn_with_clock(
    connection: &mut dyn DriveConnection,
    plan: &BurnPlan,
    options: &BurnOptions,
    cancel: &AtomicBool,
    events: &mut dyn FnMut(BurnEvent),
    clock: &dyn Clock,
) -> Result<BurnOutcome, BurnError> {
    let mut session = Session::new(connection, clock, events, cancel, options.trace);
    session.emit(BurnEvent::Phase {
        phase: BurnPhase::Checking,
    });
    let result = engine::burn(&mut session, plan, options);
    if let Err(err) = &result {
        session.emit(BurnEvent::Error(err.clone()));
    }
    result
}
