//! Platform-free disc classification: audio, blank, written or not writable.
//!
//! macOS fills [`RecordableInfo`] from DiscRecording's media info; Windows and Linux fill it
//! from MMC READ DISC INFORMATION (0x51) and GET CONFIGURATION (0x46), parsed here so the
//! byte layouts are unit tested without a drive.

use crate::cd::types::CdDiscState;

/// What a platform read found on a disc we show.
#[derive(Debug, Clone, PartialEq)]
pub enum DiscContents {
    /// First-session audio tracks as `(number, duration_seconds)`.
    Audio(Vec<(u32, f64)>),
    Blank(BlankDisc),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlankDisc {
    pub free_sectors: Option<u32>,
    pub rewritable: bool,
}

/// MMC "Disc Status" (READ DISC INFORMATION byte 2, bits 1-0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingStatus {
    Empty,
    Appendable,
    /// Closed, or random-access media (status 11b, never a CD) that we treat the same way.
    Complete,
}

/// Recording facts about a disc with no audio tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordableInfo {
    pub status: RecordingStatus,
    pub erasable: bool,
    /// Writable sectors; only meaningful for an empty disc.
    pub free_sectors: Option<u32>,
    /// False when the drive reports DVD/BD media; true when it is a CD or unknown.
    pub is_cd: bool,
}

/// State of a disc that has no audio tracks.
pub fn classify_non_audio(info: &RecordableInfo) -> CdDiscState {
    if !info.is_cd {
        return CdDiscState::NotWritable;
    }
    match info.status {
        RecordingStatus::Empty => CdDiscState::Blank,
        // No appending to partly written discs.
        RecordingStatus::Appendable => CdDiscState::Written,
        RecordingStatus::Complete if info.erasable => CdDiscState::Written,
        RecordingStatus::Complete => CdDiscState::NotWritable,
    }
}

/// The blank disc `info` describes, if it is one we can show as "Blank CD".
pub fn blank_disc(info: &RecordableInfo) -> Option<BlankDisc> {
    (classify_non_audio(info) == CdDiscState::Blank).then_some(BlankDisc {
        free_sectors: info.free_sectors,
        rewritable: info.erasable,
    })
}

/// MMC command builders and response parsers (Windows SPTD, Linux SG_IO, the CD writer).
pub mod mmc {
    use super::{RecordableInfo, RecordingStatus};

    /// Standard disc information block is 34 bytes; OPC tables may follow and are ignored.
    pub const DISC_INFORMATION_ALLOC: u16 = 34;
    /// Feature header (8 bytes) plus room for the profile list descriptor that follows.
    #[cfg(any(target_os = "windows", target_os = "linux", test))]
    pub const CONFIGURATION_ALLOC: u16 = 32;

    /// MMC profiles for CD media (CD-ROM, CD-R, CD-RW).
    const CD_PROFILES: [u16; 3] = [0x0008, 0x0009, 0x000A];

    /// READ DISC INFORMATION (0x51), data type 000b (standard disc information).
    pub fn read_disc_information_cdb() -> [u8; 10] {
        let mut cdb = [0u8; 10];
        cdb[0] = 0x51;
        cdb[7..9].copy_from_slice(&DISC_INFORMATION_ALLOC.to_be_bytes());
        cdb
    }

    /// GET CONFIGURATION (0x46), RT = 10b from feature 0: header with the current profile.
    #[cfg(any(target_os = "windows", target_os = "linux", test))]
    pub fn get_configuration_cdb() -> [u8; 10] {
        let mut cdb = [0u8; 10];
        cdb[0] = 0x46;
        cdb[1] = 0x02;
        cdb[7..9].copy_from_slice(&CONFIGURATION_ALLOC.to_be_bytes());
        cdb
    }

    /// Current profile from a GET CONFIGURATION response; `None` if short or no media profile.
    pub fn parse_current_profile(buf: &[u8]) -> Option<u16> {
        let bytes = buf.get(6..8)?;
        let profile = u16::from_be_bytes([bytes[0], bytes[1]]);
        (profile != 0).then_some(profile)
    }

    pub fn is_cd_profile(profile: u16) -> bool {
        CD_PROFILES.contains(&profile)
    }

    /// Parse a standard disc information block. `profile` is the current MMC profile, when
    /// GET CONFIGURATION answered; older drives that don't are assumed to hold a CD.
    pub fn parse_disc_information(buf: &[u8], profile: Option<u16>) -> Option<RecordableInfo> {
        let byte2 = *buf.get(2)?;
        // Data type 000b only; other types carry a different layout.
        if byte2 >> 5 != 0 {
            return None;
        }
        let status = match byte2 & 0x03 {
            0 => RecordingStatus::Empty,
            1 => RecordingStatus::Appendable,
            _ => RecordingStatus::Complete,
        };
        let free_sectors = if status == RecordingStatus::Empty {
            last_possible_lead_out_lba(buf)
        } else {
            None
        };
        Some(RecordableInfo {
            status,
            erasable: byte2 & 0x10 != 0,
            free_sectors,
            is_cd: profile.is_none_or(is_cd_profile),
        })
    }

    /// "Last Possible Lead-out Start Address" (bytes 20-23, MSF on CD). On a blank disc this
    /// is the whole writable area, since the program area starts at LBA 0.
    fn last_possible_lead_out_lba(buf: &[u8]) -> Option<u32> {
        let msf = buf.get(21..24)?;
        let (m, s, f) = (u32::from(msf[0]), u32::from(msf[1]), u32::from(msf[2]));
        if s >= 60 || f >= 75 {
            return None;
        }
        ((m * 60 + s) * 75 + f)
            .checked_sub(150)
            .filter(|&lba| lba > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::mmc::*;
    use super::*;

    /// A 34-byte standard disc information block with the given byte 2 and lead-out MSF.
    fn disc_info(byte2: u8, lead_out: [u8; 3]) -> Vec<u8> {
        let mut buf = vec![0u8; 34];
        buf[0..2].copy_from_slice(&32u16.to_be_bytes());
        buf[2] = byte2;
        buf[3] = 1;
        buf[4] = 1;
        buf[5] = 1;
        buf[6] = 1;
        // Last session lead-in start: 97:26:66 (typical ATIP), reserved byte first.
        buf[17..20].copy_from_slice(&[97, 26, 66]);
        buf[21..24].copy_from_slice(&lead_out);
        buf
    }

    fn blank_cdr() -> Vec<u8> {
        // Empty disc, last session empty (bits 3-2 = 00), 79:59:74 ATIP lead-out.
        disc_info(0b0000_0000, [79, 59, 74])
    }

    #[test]
    fn cdbs_match_mmc_layout() {
        assert_eq!(
            read_disc_information_cdb(),
            [0x51, 0, 0, 0, 0, 0, 0, 0, 34, 0]
        );
        assert_eq!(
            get_configuration_cdb(),
            [0x46, 0x02, 0, 0, 0, 0, 0, 0, 32, 0]
        );
    }

    #[test]
    fn blank_cdr_is_blank_with_80_minute_capacity() {
        let info = parse_disc_information(&blank_cdr(), Some(0x0009)).unwrap();
        assert_eq!(info.status, RecordingStatus::Empty);
        assert!(!info.erasable);
        // 79:59:74 minus the 2-second pre-gap offset.
        assert_eq!(info.free_sectors, Some(359_849));
        assert_eq!(classify_non_audio(&info), CdDiscState::Blank);
        assert_eq!(
            blank_disc(&info),
            Some(BlankDisc {
                free_sectors: Some(359_849),
                rewritable: false,
            })
        );
    }

    #[test]
    fn blank_cdrw_is_blank_and_rewritable() {
        let info =
            parse_disc_information(&disc_info(0b0001_0000, [74, 33, 0]), Some(0x000A)).unwrap();
        assert_eq!(classify_non_audio(&info), CdDiscState::Blank);
        assert!(blank_disc(&info).unwrap().rewritable);
    }

    #[test]
    fn appendable_cdr_is_written() {
        // Incomplete disc, last session incomplete (bits 3-2 = 01).
        let info =
            parse_disc_information(&disc_info(0b0000_0101, [79, 59, 74]), Some(0x0009)).unwrap();
        assert_eq!(info.status, RecordingStatus::Appendable);
        assert_eq!(info.free_sectors, None);
        assert_eq!(classify_non_audio(&info), CdDiscState::Written);
        assert_eq!(blank_disc(&info), None);
    }

    #[test]
    fn finalized_cdrw_is_written_and_finalized_cdr_is_not_writable() {
        let closed = 0b0000_1110;
        let cdrw =
            parse_disc_information(&disc_info(closed | 0x10, [0xFF; 3]), Some(0x000A)).unwrap();
        assert_eq!(classify_non_audio(&cdrw), CdDiscState::Written);

        let cdr = parse_disc_information(&disc_info(closed, [0xFF; 3]), Some(0x0009)).unwrap();
        assert_eq!(cdr.status, RecordingStatus::Complete);
        assert_eq!(classify_non_audio(&cdr), CdDiscState::NotWritable);
    }

    #[test]
    fn pressed_cdrom_is_not_writable() {
        let info =
            parse_disc_information(&disc_info(0b0000_1110, [0xFF; 3]), Some(0x0008)).unwrap();
        assert_eq!(classify_non_audio(&info), CdDiscState::NotWritable);
    }

    #[test]
    fn blank_dvd_is_not_a_blank_cd() {
        let info = parse_disc_information(&blank_cdr(), Some(0x0011)).unwrap();
        assert_eq!(classify_non_audio(&info), CdDiscState::NotWritable);
        assert_eq!(blank_disc(&info), None);
    }

    #[test]
    fn unknown_profile_is_assumed_cd() {
        let info = parse_disc_information(&blank_cdr(), None).unwrap();
        assert_eq!(classify_non_audio(&info), CdDiscState::Blank);
    }

    #[test]
    fn invalid_lead_out_leaves_free_space_unknown() {
        let info = parse_disc_information(&disc_info(0, [0xFF; 3]), None).unwrap();
        assert_eq!(info.free_sectors, None);
        assert_eq!(classify_non_audio(&info), CdDiscState::Blank);
    }

    #[test]
    fn rejects_short_and_non_standard_responses() {
        assert_eq!(parse_disc_information(&[0, 0], None), None);
        // Data type 001b (track resources) has a different layout.
        assert_eq!(
            parse_disc_information(&disc_info(0b0010_0000, [79, 59, 74]), None),
            None
        );
        // A truncated block still classifies; only the free space is unknown.
        let info = parse_disc_information(&blank_cdr()[..8], None).unwrap();
        assert_eq!(info.free_sectors, None);
    }

    #[test]
    fn current_profile_from_feature_header() {
        let mut header = vec![0u8; 8];
        header[6..8].copy_from_slice(&0x0009u16.to_be_bytes());
        assert_eq!(parse_current_profile(&header), Some(0x0009));
        assert!(is_cd_profile(0x0009));
        assert!(!is_cd_profile(0x0011));
        assert_eq!(parse_current_profile(&[0u8; 8]), None);
        assert_eq!(parse_current_profile(&[0u8; 6]), None);
    }
}
