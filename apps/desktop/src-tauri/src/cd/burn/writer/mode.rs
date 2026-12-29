//! Which kind of burn a drive gets, and what is lost on the way down.
//!
//! | Drive | Burn |
//! | --- | --- |
//! | Session-at-once and CD-Text | gapless, with CD-Text |
//! | Session-at-once only | gapless, no CD-Text |
//! | Track-at-once only | 2 s before every track, no CD-Text |
//! | Can't write, or the disc isn't blank | refused |

use serde::Serialize;

use super::capabilities::{DriveReport, WriteSupport};
use super::connection::SenseData;
use super::error::BurnErrorCode;
use super::events::{Downgrade, DowngradeReason, DroppedFeature};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BurnMode {
    GaplessWithCdText,
    Gapless,
    TrackAtOnce,
}

/// Why the drive or the disc can't be used at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    pub code: BurnErrorCode,
    pub message: &'static str,
}

pub const CANT_BURN: Refusal = Refusal {
    code: BurnErrorCode::DriveCantBurn,
    message: "This drive can't burn CDs.",
};

impl BurnMode {
    pub fn support(self, report: &DriveReport) -> Option<WriteSupport> {
        match self {
            Self::GaplessWithCdText | Self::Gapless => report.session_at_once,
            Self::TrackAtOnce => report.track_at_once,
        }
    }

    /// The next row down, if the drive can do it.
    pub fn next_down(self, report: &DriveReport) -> Option<Self> {
        match self {
            Self::GaplessWithCdText => Some(Self::Gapless),
            Self::Gapless => report.track_at_once.map(|_| Self::TrackAtOnce),
            Self::TrackAtOnce => None,
        }
    }
}

/// The best burn for this drive and disc, and what it leaves out. `wants_cd_text` is false when
/// the burn has no text, so nothing is lost by not writing any.
pub fn choose_mode(
    report: &DriveReport,
    wants_cd_text: bool,
) -> Result<(BurnMode, Option<Downgrade>), Refusal> {
    if report.session_at_once.is_none() && report.track_at_once.is_none() {
        return Err(CANT_BURN);
    }
    if !report.disc.is_cd {
        return Err(Refusal {
            code: BurnErrorCode::NotACd,
            message: "This isn't a recordable CD. Insert a blank CD-R or CD-RW.",
        });
    }
    if !report.disc.blank {
        return Err(Refusal {
            code: BurnErrorCode::DiscNotBlank,
            message: "This disc already has something on it. Insert a blank disc.",
        });
    }
    let (mode, reason) = match (report.session_at_once, report.track_at_once) {
        (Some(_), _) if !wants_cd_text => return Ok((BurnMode::Gapless, None)),
        (Some(_), _) if !report.cd_text => (BurnMode::Gapless, DowngradeReason::Unsupported),
        (Some(_), _) if report.disc.lead_in_start.is_none() => {
            (BurnMode::Gapless, DowngradeReason::LeadInUnknown)
        }
        (Some(_), _) => return Ok((BurnMode::GaplessWithCdText, None)),
        (None, Some(_)) => (BurnMode::TrackAtOnce, DowngradeReason::Unsupported),
        (None, None) => return Err(CANT_BURN),
    };
    Ok((mode, Some(downgrade(mode, wants_cd_text, reason, None))))
}

/// Describes landing on `mode`.
pub fn downgrade(
    mode: BurnMode,
    lost_cd_text: bool,
    reason: DowngradeReason,
    sense: Option<SenseData>,
) -> Downgrade {
    let lost_gapless = mode == BurnMode::TrackAtOnce;
    let mut dropped = Vec::new();
    if lost_gapless {
        dropped.push(DroppedFeature::Gapless);
    }
    if lost_cd_text {
        dropped.push(DroppedFeature::CdText);
    }
    let message = match (lost_gapless, lost_cd_text) {
        (true, true) => "This drive can't burn gapless discs or CD-Text.",
        (true, false) => "This drive can't burn gapless discs.",
        _ => "This drive can't write CD-Text. Track names won't be on the disc.",
    };
    Downgrade {
        dropped,
        reason,
        message: message.to_string(),
        sense,
    }
}
