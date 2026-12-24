//! What the drive and the disc in it can do.

use std::time::Duration;

use serde::Serialize;

use super::commands::{self, Atip};
use super::connection::{CommandError, DataPhase};
use super::error::{BurnError, BurnErrorCode};
use super::mode::CANT_BURN;
use super::session::Session;
use crate::cd::platform::disc_state::mmc;
use crate::cd::platform::disc_state::RecordingStatus;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use crate::cd::types::CdWriteCapabilities;

const FEATURE_CD_TRACK_AT_ONCE: u16 = 0x002D;
const FEATURE_CD_MASTERING: u16 = 0x002E;

const TIMEOUT: Duration = Duration::from_secs(20);

/// What the drive offers for one way of writing (feature 2Dh or 2Eh).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteSupport {
    /// Can run with the laser off.
    pub test_burn: bool,
    /// Pauses instead of ruining the disc when it runs out of data.
    pub underrun_protection: bool,
    #[serde(skip)]
    rewritable: bool,
    /// Takes R-W subchannel data from us, which is where CD-Text goes.
    #[serde(skip)]
    subchannel: bool,
}

/// The recordable disc in the drive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscReport {
    pub is_cd: bool,
    pub blank: bool,
    pub rewritable: bool,
    /// Sectors a burn can use, from the start of track 1 to the lead-out.
    pub capacity_sectors: Option<u32>,
    /// Best guess from the disc's lead-in address; brands often sell discs others make.
    pub manufacturer: Option<&'static str>,
    /// Address of the first lead-in sector.
    pub lead_in_start: Option<i32>,
}

/// Everything the writer asks before a burn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveReport {
    /// `None` when the drive can't write this disc session-at-once.
    pub session_at_once: Option<WriteSupport>,
    /// `None` when the drive can't write this disc track-at-once.
    pub track_at_once: Option<WriteSupport>,
    pub cd_text: bool,
    pub disc: DiscReport,
    /// Units of 1000 bytes/s, fastest first. Empty when the drive doesn't say.
    pub write_speeds: Vec<u32>,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl DriveReport {
    /// What the UI is told about a blank disc in this drive.
    pub fn write_capabilities(&self) -> CdWriteCapabilities {
        CdWriteCapabilities {
            session_at_once: self.session_at_once.is_some(),
            cd_text: self.cd_text && self.disc.lead_in_start.is_some(),
        }
    }
}

/// Ask the drive and the disc what they can do. Fails if there is no disc to ask about.
pub(super) fn probe(session: &mut Session<'_>) -> Result<DriveReport, BurnError> {
    let configuration = read_configuration(session)?;
    let profile = mmc::parse_current_profile(&configuration);

    let mut disc_info = [0u8; mmc::DISC_INFORMATION_ALLOC as usize];
    session
        .command(
            &mmc::read_disc_information_cdb(),
            DataPhase::In(&mut disc_info),
            TIMEOUT,
        )
        .map_err(|err| {
            let writes = commands::features(&configuration)
                .any(|(code, _)| matches!(code, FEATURE_CD_TRACK_AT_ONCE | FEATURE_CD_MASTERING));
            // A read-only drive doesn't know the command.
            if err.is_rejection() && !writes {
                session.error(CANT_BURN.code, CANT_BURN.message)
            } else {
                session.fail(&err)
            }
        })?;
    let recordable = mmc::parse_disc_information(&disc_info, profile).ok_or_else(|| {
        session.error(
            BurnErrorCode::DriveFault,
            "The drive's description of the disc makes no sense.",
        )
    })?;

    let atip = if recordable.is_cd {
        read_atip(session)?
    } else {
        None
    };
    let lead_in = atip
        .map(|atip| atip.lead_in_start)
        .or_else(|| commands::disc_information_lead_in(&disc_info));
    let disc = DiscReport {
        is_cd: recordable.is_cd,
        blank: recordable.status == RecordingStatus::Empty,
        rewritable: recordable.erasable || atip.is_some_and(|atip| atip.rewritable),
        capacity_sectors: atip
            .and_then(|atip| atip.capacity)
            .or(recordable.free_sectors),
        manufacturer: lead_in.and_then(manufacturer),
        lead_in_start: lead_in.and_then(commands::lead_in_lba),
    };

    let mut session_at_once = None;
    let mut track_at_once = None;
    for (code, data) in commands::features(&configuration) {
        let Some(&flags) = data.first() else { continue };
        let support = WriteSupport {
            test_burn: flags & 0x04 != 0,
            underrun_protection: flags & 0x40 != 0,
            rewritable: flags & 0x02 != 0,
            subchannel: flags & 0x01 != 0,
        };
        if disc.rewritable && !support.rewritable {
            continue;
        }
        match code {
            FEATURE_CD_MASTERING if flags & 0x20 != 0 => session_at_once = Some(support),
            FEATURE_CD_TRACK_AT_ONCE => track_at_once = Some(support),
            _ => {}
        }
    }

    Ok(DriveReport {
        cd_text: session_at_once.is_some_and(|sao| sao.subchannel),
        session_at_once,
        track_at_once,
        disc,
        write_speeds: read_write_speeds(session)?,
    })
}

/// The whole GET CONFIGURATION response, or an empty one from a drive too old to know the
/// command (and too old for us to burn with).
fn read_configuration(session: &mut Session<'_>) -> Result<Vec<u8>, BurnError> {
    let mut header = [0u8; 8];
    if optional(session, &commands::get_configuration(8), &mut header)?.is_none() {
        return Ok(Vec::new());
    }
    let length = commands::configuration_length(&header)
        .unwrap_or(0)
        .clamp(header.len(), 16 * 1024);
    let mut response = vec![0u8; length];
    let read = optional(
        session,
        &commands::get_configuration(length as u16),
        &mut response,
    )?;
    response.truncate(read.unwrap_or(0));
    Ok(response)
}

fn read_atip(session: &mut Session<'_>) -> Result<Option<Atip>, BurnError> {
    let mut buf = [0u8; commands::ATIP_LEN];
    let cdb = commands::read_atip(buf.len() as u16);
    let read = optional(session, &cdb, &mut buf)?;
    Ok(read.and_then(|read| commands::parse_atip(&buf[..read])))
}

fn read_write_speeds(session: &mut Session<'_>) -> Result<Vec<u32>, BurnError> {
    const MAX_DESCRIPTORS: u16 = 32;
    let mut buf = [0u8; 8 + 16 * MAX_DESCRIPTORS as usize];
    let cdb = commands::get_write_speeds(MAX_DESCRIPTORS);
    let read = optional(session, &cdb, &mut buf)?;
    Ok(read.map_or_else(Vec::new, |read| commands::parse_write_speeds(&buf[..read])))
}

/// Read something the burn can do without: any answer from the drive other than data is `None`,
/// and only losing the drive is an error.
fn optional(
    session: &mut Session<'_>,
    cdb: &[u8],
    buf: &mut [u8],
) -> Result<Option<usize>, BurnError> {
    let max = buf.len();
    match session.command(cdb, DataPhase::In(buf), TIMEOUT) {
        Ok(read) => Ok(Some(read.min(max))),
        Err(CommandError::Sense(_)) => Ok(None),
        Err(err) => Err(session.fail(&err)),
    }
}

/// The company that made the disc, from the lead-in start its ATIP carries. The last digit of
/// the frame tells apart dye types, not makers.
fn manufacturer((minute, second, frame): (u8, u8, u8)) -> Option<&'static str> {
    Some(match (minute, second, frame / 10) {
        (97, 15, 1) | (97, 31, 0) => "Ritek",
        (97, 17, 0) => "Moser Baer",
        (97, 22, 6) => "Daxon",
        (97, 24, 0) => "Taiyo Yuden",
        (97, 24, 1) => "Sony",
        (97, 26, 5) => "Lead Data",
        (97, 26, 6) => "CMC Magnetics",
        (97, 27, 1) => "Plasmon",
        (97, 32, 1) => "Prodisc",
        (97, 34, 2) => "Mitsubishi Chemical (Verbatim)",
        _ => return None,
    })
}
