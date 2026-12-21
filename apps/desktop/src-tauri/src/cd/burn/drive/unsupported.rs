//! Platforms the writer can't reach a drive on yet. Everything is refused as `Unavailable`, which
//! the UI shows instead of offering a burn.

use std::time::Duration;

use crate::cd::burn::writer::capabilities::DriveReport;
use crate::cd::burn::writer::connection::{CommandError, DataPhase, DriveConnection};
use crate::cd::burn::writer::error::{BurnError, BurnErrorCode, Position};
use crate::cd::burn::writer::events::BurnPhase;

fn unavailable() -> BurnError {
    BurnError::new(
        BurnErrorCode::Unavailable,
        "Spiral can't burn CDs on this system yet.",
        Position {
            phase: BurnPhase::Checking,
            sector: None,
            disc_spoiled: false,
        },
    )
}

pub fn query_drive(_drive_id: &str) -> Result<DriveReport, BurnError> {
    Err(unavailable())
}

/// Never exists: claiming always fails.
pub enum ClaimedDrive {}

impl ClaimedDrive {
    pub fn claim(_drive_id: &str) -> Result<Self, BurnError> {
        Err(unavailable())
    }

    pub fn release(self) -> Option<String> {
        match self {}
    }
}

impl DriveConnection for ClaimedDrive {
    fn execute(
        &mut self,
        _cdb: &[u8],
        _data: DataPhase<'_>,
        _timeout: Duration,
    ) -> Result<usize, CommandError> {
        match *self {}
    }
}
