//! Burn failures, in words a person can act on.

use serde::Serialize;

use super::connection::{CommandError, SenseData};
use super::events::BurnPhase;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BurnErrorCode {
    /// Spiral can't burn on this platform.
    #[cfg_attr(
        any(target_os = "macos", target_os = "windows", target_os = "linux"),
        allow(dead_code)
    )]
    Unavailable,
    /// The plan contradicts itself: a bug or a changed temp file, not the drive.
    InvalidPlan,
    DriveCantBurn,
    NotACd,
    DiscNotBlank,
    NoDisc,
    /// Another app, or another part of Spiral, is using the drive.
    DriveInUse,
    TooLong,
    TestBurnUnsupported,
    Cancelled,
    /// A track couldn't be read or decoded; [`BurnError::track`] says which.
    TrackUnreadable,
    /// Shorter than the 4 seconds a CD track needs.
    TrackTooShort,
    /// The computer couldn't store the prepared audio.
    Storage,
    /// The prepared audio could not be read.
    Source,
    CueSheetRejected,
    CommandRejected,
    WriteFailed,
    Underrun,
    Calibration,
    FinishingFailed,
    WriteProtected,
    DiscChanged,
    DriveReset,
    DriveNotReady,
    DriveFault,
    DriveGone,
    Timeout,
    Unknown,
}

/// What is likely to help.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RetryHint {
    /// Trying again won't change anything.
    None,
    /// The same disc can be used again.
    SameDisc,
    NewDisc,
    NewDiscOrLowerSpeed,
    CheckDrive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnError {
    pub code: BurnErrorCode,
    /// Plain-language meaning, in English. `code` is what the UI translates.
    pub message: String,
    pub phase: BurnPhase,
    /// Disc address (LBA) being written; negative in the lead-in and first pregap.
    pub sector: Option<i32>,
    /// The track to blame, counted from 1, when one is.
    pub track: Option<u8>,
    pub sense: Option<SenseData>,
    pub retry: RetryHint,
    /// The laser was on, so the disc is most likely unusable.
    pub disc_spoiled: bool,
}

impl std::fmt::Display for BurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BurnError {}

/// Where the burn was when something went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub phase: BurnPhase,
    pub sector: Option<i32>,
    pub disc_spoiled: bool,
}

impl BurnError {
    pub fn new(code: BurnErrorCode, message: impl Into<String>, at: Position) -> Self {
        use BurnErrorCode as C;
        let retry = match code {
            C::Unavailable | C::DriveCantBurn | C::TestBurnUnsupported | C::TrackTooShort => {
                RetryHint::None
            }
            C::InvalidPlan | C::TooLong | C::CueSheetRejected | C::CommandRejected
                if !at.disc_spoiled =>
            {
                RetryHint::None
            }
            C::NotACd | C::DiscNotBlank | C::NoDisc | C::WriteProtected => RetryHint::NewDisc,
            C::WriteFailed | C::Underrun | C::Calibration => RetryHint::NewDiscOrLowerSpeed,
            C::DriveGone | C::DriveFault | C::DriveReset | C::Timeout => RetryHint::CheckDrive,
            _ if at.disc_spoiled => RetryHint::NewDisc,
            _ => RetryHint::SameDisc,
        };
        Self {
            code,
            message: message.into(),
            phase: at.phase,
            sector: at.sector,
            track: None,
            sense: None,
            retry,
            disc_spoiled: at.disc_spoiled,
        }
    }

    /// Something broke in Spiral itself, before any drive was involved.
    pub fn internal(error: impl std::fmt::Display) -> Self {
        let at = Position {
            phase: BurnPhase::Checking,
            sector: None,
            disc_spoiled: false,
        };
        Self::new(BurnErrorCode::Unknown, error.to_string(), at)
    }

    /// Translate a failed command.
    pub fn from_command(error: &CommandError, at: Position) -> Self {
        let (code, meaning) = match error {
            CommandError::Sense(sense) => translate_sense(sense),
            CommandError::Timeout => (BurnErrorCode::Timeout, "The drive stopped responding."),
            CommandError::Gone => (BurnErrorCode::DriveGone, "The drive was disconnected."),
            CommandError::Transport(_) => (
                BurnErrorCode::DriveFault,
                "The computer couldn't talk to the drive.",
            ),
        };
        let mut message = match at.sector {
            // Disc time as a player shows it.
            Some(sector) if sector >= 0 => format!(
                "Burn failed at {}:{:02}. {meaning}",
                sector / 75 / 60,
                sector / 75 % 60
            ),
            Some(_) => format!("Burn failed at the start of the disc. {meaning}"),
            None => meaning.to_string(),
        };
        if let CommandError::Transport(detail) = error {
            message.push_str(&format!(" ({detail})"));
        }
        Self {
            sense: error.sense(),
            ..Self::new(code, message, at)
        }
    }
}

/// The meaning of the sense codes a burn can run into (SPC and MMC-3 sense code lists).
pub fn translate_sense(sense: &SenseData) -> (BurnErrorCode, &'static str) {
    use BurnErrorCode as C;
    match (sense.key, sense.asc, sense.ascq) {
        (_, 0x3A, _) => (C::NoDisc, "There is no disc in the drive."),
        (_, 0x0C, 0x09) | (_, 0x0C, 0x0D) => (
            C::Underrun,
            "The drive ran out of data while writing. Try a lower speed.",
        ),
        (_, 0x73, _) => (
            C::Calibration,
            "The drive couldn't adjust its laser to this disc. Try a new disc or another brand.",
        ),
        (_, 0x72, _) => (C::FinishingFailed, "The drive couldn't finish the disc."),
        (_, 0x27, _) | (7, _, _) => (C::WriteProtected, "The disc is write-protected."),
        (_, 0x30, _) | (5, 0x64, _) => (C::NotACd, "The drive can't write this type of disc."),
        (6, 0x28, _) => (
            C::DiscChanged,
            "The disc was changed or the tray was opened.",
        ),
        (6, 0x29, _) => (C::DriveReset, "The drive was reset."),
        (_, 0x3E, _) | (_, 0x08, _) | (_, 0x44, _) | (4, _, _) => {
            (C::DriveFault, "The drive reported a hardware fault.")
        }
        (2, _, _) => (C::DriveNotReady, "The drive isn't ready."),
        (3, _, _) | (_, 0x0C, _) | (_, 0x09, _) => (
            C::WriteFailed,
            "The disc may be faulty. Try a new disc or a lower speed.",
        ),
        (5, 0x63, _) | (5, 0x21, _) => (
            C::CommandRejected,
            "The drive refused to write at this position on the disc.",
        ),
        (5, _, _) => (C::CommandRejected, "The drive refused a command."),
        (0x0B, _, _) => (C::DriveFault, "The drive gave up on a command."),
        _ => (C::Unknown, "The drive reported an error it didn't explain."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_sense_codes_have_a_meaning() {
        use BurnErrorCode as C;
        for (key, asc, ascq, code) in [
            (2, 0x3A, 0x01, C::NoDisc),
            (2, 0x04, 0x00, C::DriveNotReady),
            (3, 0x0C, 0x00, C::WriteFailed),
            (3, 0x0C, 0x09, C::Underrun),
            (3, 0x73, 0x03, C::Calibration),
            (4, 0x09, 0x01, C::DriveFault),
            (4, 0x44, 0x00, C::DriveFault),
            (5, 0x24, 0x00, C::CommandRejected),
            (5, 0x30, 0x05, C::NotACd),
            (3, 0x72, 0x01, C::FinishingFailed),
            (6, 0x28, 0x00, C::DiscChanged),
            (6, 0x29, 0x00, C::DriveReset),
            (7, 0x27, 0x00, C::WriteProtected),
            (9, 0x80, 0x00, C::Unknown),
        ] {
            let sense = SenseData::new(key, asc, ascq);
            assert_eq!(translate_sense(&sense).0, code, "{sense}");
        }
    }

    #[test]
    fn message_says_where_on_the_disc_it_failed() {
        let at = |sector| Position {
            phase: BurnPhase::Track { number: 9, of: 12 },
            sector,
            disc_spoiled: true,
        };
        let error = CommandError::Sense(SenseData::new(3, 0x0C, 0));
        let error = BurnError::from_command(&error, at(Some((34 * 60 + 12) * 75)));
        assert_eq!(
            error.message,
            "Burn failed at 34:12. The disc may be faulty. Try a new disc or a lower speed."
        );
        assert_eq!(error.retry, RetryHint::NewDiscOrLowerSpeed);
    }

    #[test]
    fn sense_is_parsed_in_both_formats() {
        let mut fixed = [0u8; 18];
        fixed[0] = 0xF1;
        fixed[2] = 0x03;
        fixed[12] = 0x0C;
        fixed[13] = 0x09;
        let sense = SenseData::parse(&fixed).unwrap();
        assert!(sense.deferred);
        assert_eq!((sense.key, sense.asc, sense.ascq), (3, 0x0C, 0x09));
        assert_eq!(
            SenseData::parse(&[0x72, 0x05, 0x26, 0x00]),
            Some(SenseData::new(5, 0x26, 0))
        );
        assert_eq!(SenseData::parse(&[0; 18]), None);
        assert_eq!(SenseData::parse(&[]), None);
    }
}
