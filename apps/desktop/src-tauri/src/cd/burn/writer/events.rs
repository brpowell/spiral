//! What the writer reports while it works. The burn screen, the activity log and the tests all
//! read the same stream.

use serde::Serialize;

use super::connection::SenseData;
use super::error::BurnError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "name", rename_all = "camelCase")]
pub enum BurnPhase {
    Checking,
    /// Reported by the burn job, before the writer starts.
    PreparingAudio,
    Calibrating,
    LeadIn,
    Track {
        number: u8,
        of: u8,
    },
    LeadOut,
    Finishing,
    /// Reported by the burn job, after the writer is done.
    Verifying,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DroppedFeature {
    Gapless,
    CdText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DowngradeReason {
    /// The drive says it can't.
    Unsupported,
    /// Neither the disc nor the drive says where the lead-in starts, so CD-Text has no place.
    LeadInUnknown,
    /// The drive said it could, then refused the cue sheet.
    CueSheetRejected,
    /// The drive said it could write CD-Text, then refused the first of it.
    LeadInRejected,
    /// The drive said it could write session-at-once, then refused to be set up for it.
    ParametersRejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Downgrade {
    pub dropped: Vec<DroppedFeature>,
    pub reason: DowngradeReason,
    pub message: String,
    pub sense: Option<SenseData>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BurnEvent {
    Phase {
        phase: BurnPhase,
    },
    /// Sectors on the disc out of all we send, the CD-Text lead-in included.
    Progress {
        written: u32,
        total: u32,
    },
    Buffer {
        /// `None` when the drive doesn't report its buffer.
        drive_percent: Option<u8>,
        our_percent: u8,
        /// Times the drive's buffer ran dry, so it had to pause the laser. Worked out from the
        /// buffer readings; drives don't report their pauses.
        underrun_pauses: u32,
    },
    /// Units of 1000 bytes/s; 1x is 176.4.
    Speed {
        /// `None` means the drive's maximum.
        requested: Option<u16>,
        actual: u32,
    },
    Downgrade(Downgrade),
    Error(BurnError),
    /// Only with [`BurnOptions::trace`](super::BurnOptions::trace).
    Command {
        name: &'static str,
        cdb: String,
        result: String,
        micros: u64,
    },
}
